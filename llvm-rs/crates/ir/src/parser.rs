//! Textual LLVM IR parser for the first Track B slice.
//!
//! Supported: module headers, named types, globals, declarations,
//! definitions, integer/float/aggregate constants, the core instruction set,
//! raw attribute spellings, and module-level metadata strings and nodes. Debug
//! metadata attachments are later milestones.

use std::borrow::Cow;
use std::cell::Cell;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use llvm_rust_support::{
    ClearForReuse, Error, FastHashMap, FastHashSet, FastHasher, Result, Span, Symbol,
};

use crate::constant::{ConstExpr, ConstId, ConstKind, Constant, GepExpr, InlineAsmData};
use crate::debug::{self, DebugInt, DebugKind, DebugNode, DebugRecord, DebugRecordKind};
use crate::debug_fields::{self, Field, FieldType, NamedField};
use crate::function::{
    BlockId, FuncId, Function, LOCAL_SLOT_PREFIX, LocalId, empty_attributes, into_attributes,
};
use crate::inst::{
    Alignment, AtomicOrdering, AtomicRmwOp, Attribute, BinOp, CallData, CastOp, CmpXchgData,
    FastMath, FcmpPred, GepIndex, IcmpPred, InsertValueData, InstKind, Instruction, IntFlags,
    LandingPadClause, MetadataAttachment, OperandBundle, SyncScope, TailKind, alignment,
    append_metadata_attachment, merge_metadata_attachments,
};
use crate::intrinsic_legacy::{is_upgraded_signature, replacement_overloads};
use crate::intrinsic_types::{Intrinsic, MangledName};
use crate::linkage::{Linkage, Visibility};
use crate::module::{
    CodeModel, ComdatSelection, DllStorageClass, Global, GlobalId, GlobalKind, Metadata,
    MetadataId, MetadataOperand, Module, Replacement, ThreadLocal,
    UseListOrder as ModuleUseListOrder, UseListTarget, canonicalize_section_name, operand_const_id,
};
use crate::names::{
    decode_name_bytes, quote_bytes, unescape_lexed_bytes, unescape_lexed_name, write_quoted_bytes,
};
use crate::summary::{
    AllocInfo, CallsiteInfo, GlobalSummary, ImportType, MibInfo, ModuleSummary, RefKind,
    SummaryCall, SummaryFlags, SummaryKind, SummaryModule, SummaryRef, TypeIdCompatibleVtable,
    TypeIdSummary, TypeNameIndex, ValueSummary, WpdByArg, WpdResolution,
};
use crate::ty::{
    FloatKind, INVALID_TYPE, Type, TypeId, struct_key, struct_name, write_i128, write_u64,
};
use crate::value::{Operand, OperandKind};

/// Parser error. Kept as an alias so callers can use the shared error type.
pub type ParseError = Error;

const MAX_ADDRSPACE: u128 = (1 << 24) - 1;

/// Parses one textual IR module.
pub fn lex_count(source: &str) -> core::result::Result<usize, ParseError> {
    let mut lexer = Lexer::new(source);
    let mut count = 0;
    while lexer.next_token()?.is_some() {
        count += 1;
    }
    Ok(count)
}

pub fn parse_module(source: &str) -> core::result::Result<Module, ParseError> {
    parse_module_with_release(source, |_| {})
}

/// Parses a module and keeps its debug info as written, as C++'s
/// `parseAssemblyFileWithIndexNoUpgradeDebugInfo` does: the caller runs
/// [`Module::upgrade_debug_info`] when it wants C++'s `UpgradeDebugInfo`
/// (llvm-as does unless given `-disable-verify`). [`parse_module`] instead
/// drops debug info that the C++ reader would reject.
pub fn parse_module_without_debug_info_upgrade(
    source: &str,
) -> core::result::Result<Module, ParseError> {
    parse_module_with_options(Lexer::new(source), |_| {}, false)
}

/// Parses a module that may have any bytes in its strings and comments, as
/// [`parse_module`] or, to keep the debug info as written,
/// [`parse_module_without_debug_info_upgrade`] does.
pub fn parse_module_bytes(
    source: &[u8],
    keep_debug_info: bool,
) -> core::result::Result<Module, ParseError> {
    if let Ok(source) = core::str::from_utf8(source) {
        return parse_module_with_options(Lexer::new(source), |_| {}, !keep_debug_info);
    }
    let text: String = source
        .iter()
        .map(|&byte| {
            if byte.is_ascii() {
                byte as char
            } else {
                '\x7f'
            }
        })
        .collect();
    let lexer = Lexer {
        bytes: source,
        ..Lexer::new(&text)
    };
    parse_module_with_options(lexer, |_| {}, !keep_debug_info)
}

/// Finds where the lines of metadata at the end of a module start.
///
/// Other constructs can follow a node on its line: [`parse_metadata_block`]
/// rejects those.
///
/// Reads the lines from the end, up to the first that is no metadata: a module
/// without such a block costs one line, not a pass over all its text.
pub fn metadata_suffix_start(source: &str) -> Option<usize> {
    let mut offset = source.len();
    let mut start = None;
    for line in source.split_inclusive('\n').rev() {
        offset -= line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with('!') {
            start = Some(offset);
        } else if !trimmed.is_empty() && !trimmed.starts_with(';') {
            break;
        }
    }
    let start = start?;
    let prefix = &source[..start];
    if !prefix.contains("define ") && !prefix.contains("declare ") {
        return None;
    }
    Some(start)
}

/// About where the metadata at the end of a module starts. It has no functions
/// and few constants, and can be most of the text, so an estimate of their
/// number leaves it out.
///
/// A binary search for the first line of metadata. It is off where lines are
/// long, blank lines or comments are between the metadata, or not all of it is
/// at the end.
fn estimate_metadata_start(source: &str) -> usize {
    let source = source.as_bytes();
    let (mut low, mut high) = (0, source.len());
    while high - low > 4096 {
        let middle = low + (high - low) / 2;
        let line_end = source[middle..high].iter().position(|&byte| byte == b'\n');
        match line_end.map(|len| middle + len + 1) {
            Some(line) if line < high && source[line] != b'!' => low = line,
            _ => high = middle,
        }
    }
    high
}

/// A parsed function/global prefix waiting for the metadata block.
pub struct PrefixParse<'a> {
    parser: Parser<'a>,
}

/// Parses what is before `split` in `source`, where its metadata block starts.
pub fn parse_prefix(
    source: &str,
    split: usize,
) -> core::result::Result<PrefixParse<'_>, ParseError> {
    let mut parser = Parser::new(Lexer::new(&source[..split]));
    // The word counts wherever it is, as for one parser.
    parser.record_uses = source.contains("uselistorder");
    parser.intern_exprs = parser.record_uses;
    parser.reserve_for(split);
    parser.ensure(2);
    parser.parse_top_level()?;
    if let Some(error) = parser.lex_error {
        return Err(error);
    }
    Ok(PrefixParse { parser })
}

impl PrefixParse<'_> {
    /// Keeps the module's debug info as written: see
    /// [`parse_module_without_debug_info_upgrade`].
    pub fn keep_debug_info(&mut self) {
        self.parser.drop_invalid_debug_info = false;
    }

    /// Merges the metadata block of the source and finishes the module, as if
    /// one parser had read both.
    ///
    /// That parser finds equal nodes as it reads them, and the ids of all
    /// later entries depend on what it finds. The two parsers here do not see
    /// each other's nodes. The merge gives the block the prefix's entries for
    /// equal strings, values and expressions. It does not look for other
    /// nodes: a prefix with a definition or such a node is an error, and the
    /// caller parses the source in one go.
    pub fn merge_metadata_and_finish(
        mut self,
        block: MetadataBlock<'_>,
    ) -> core::result::Result<Module, ParseError> {
        let unsupported = || Error::parse("split metadata merge is unsupported");
        if self.parser.next_metadata_order != 0
            || !self.parser.metadata_redirects.is_empty()
            || !self.parser.debug_node_cache.is_empty()
            || !self.parser.module.has_only_simple_metadata()
        {
            return Err(unsupported());
        }
        let dest_slots: Vec<(u32, MetadataId)> = self.parser.metadata_slots.iter().collect();
        let mut expressions: Vec<(MetadataId, MetadataId)> = block
            .expressions
            .iter()
            .filter_map(|(text, &id)| Some((id, *self.parser.di_expression_cache.get(text)?)))
            .collect();
        expressions.extend(block.empty_expression.zip(self.parser.empty_di_expression));
        let (slots, redirects) = self
            .parser
            .module
            .merge_metadata_block(block, &dest_slots, &expressions)
            .ok_or_else(unsupported)?;
        for (number, id) in slots {
            self.parser.metadata_slots.set(number, id);
        }
        self.parser.metadata_redirects.extend(redirects);
        finish_parsed_module(self.parser, true)
    }
}

/// The metadata block at the end of a module, parsed on its own.
pub struct MetadataBlock<'a> {
    pub(crate) module: Module,
    /// The entry of each number that the block defines or refers to.
    pub(crate) slots: Vec<(u32, MetadataId)>,
    /// The entries that parsing found equal to others.
    pub redirects: FastHashMap<MetadataId, MetadataId>,
    /// The numbers whose definition was such an entry, with that entry.
    pub(crate) redirected_numbers: Vec<(u32, MetadataId)>,
    /// The expressions written in place, by their text, and the empty one.
    expressions: FastHashMap<&'a str, MetadataId>,
    empty_expression: Option<MetadataId>,
}

/// Parses the metadata block of a module. What it does not define stays a
/// placeholder. Anything but metadata in it is an error, as the merge would
/// lose it.
pub fn parse_metadata_block(source: &str) -> core::result::Result<MetadataBlock<'_>, ParseError> {
    let mut parser = Parser::new(Lexer::new(source));
    parser.record_uses = false;
    parser.metadata_only = true;
    parser.redirected_numbers = Some(Vec::new());
    parser.ensure(2);
    parser.parse_top_level()?;
    Ok(MetadataBlock {
        redirected_numbers: parser.redirected_numbers.take().unwrap_or_default(),
        slots: parser.metadata_slots.iter().collect(),
        redirects: std::mem::take(&mut parser.metadata_redirects),
        expressions: std::mem::take(&mut parser.di_expression_cache),
        empty_expression: parser.empty_di_expression,
        module: parser.module,
    })
}

/// Parses a module and reports how much of the source has been consumed.
///
/// The callback runs after each top-level construct. It lets a memory-mapped
/// caller release pages that the parser can no longer read on the success
/// path. Diagnostics still re-fault released pages when needed.
pub fn parse_module_with_release<'a>(
    source: &'a str,
    release: impl FnMut(usize) + 'a,
) -> core::result::Result<Module, ParseError> {
    parse_module_with_options(Lexer::new(source), release, true)
}

fn parse_module_with_options<'a>(
    lexer: Lexer<'a>,
    release: impl FnMut(usize) + 'a,
    drop_invalid_debug_info: bool,
) -> core::result::Result<Module, ParseError> {
    let source = lexer.source;
    let mut parser = Parser::new(lexer);
    parser.drop_invalid_debug_info = drop_invalid_debug_info;
    parser.record_uses = source.contains("uselistorder");
    parser.intern_exprs = parser.record_uses;
    parser.release = Some(Box::new(release));
    parser.reserve_for(estimate_metadata_start(source));
    parser.ensure(2);
    parser.parse_top_level()?;
    if let Some(error) = parser.lex_error {
        return Err(error);
    }
    finish_parsed_module(parser, true)
}

fn finish_parsed_module(
    mut parser: Parser<'_>,
    uniquify: bool,
) -> core::result::Result<Module, ParseError> {
    let number_error = parser.lexer.number_error.take();
    finish_module(parser, uniquify).map_err(|error| number_error.unwrap_or(error))
}

fn finish_module(
    mut parser: Parser<'_>,
    uniquify: bool,
) -> core::result::Result<Module, ParseError> {
    if let Some(error) = parser.undefined_block_address() {
        return Err(error);
    }
    parser.check_forward_dso_local_equivalents()?;
    let undefined = parser.undefined_struct();
    if let Some(error) = undefined.or_else(|| parser.undefined_comdat()) {
        return Err(error);
    }
    parser.finish_metadata()?;
    // C++ reports it after the errors in debug locations and in the calls of
    // intrinsics that nothing declares.
    let undefined = parser.undefined_global();
    let summary = parser.finalize_summary();
    if undefined.is_none() {
        summary?;
    }
    if uniquify {
        parser.module.uniquify_metadata();
    }
    parser.module.resolve_forward_references();
    parser.module.resolve_forward_operands()?;
    parser.check_debug_locations()?;
    parser.module.cleanup_retained_nodes();
    let program_addrspace = parser.module.program_address_space();
    let explicit_addrspaces = std::mem::take(&mut parser.explicit_function_addrspaces);
    for function in parser.module.functions.values_mut() {
        if !explicit_addrspaces.contains(&function.name) {
            function.addrspace = program_addrspace;
        }
    }
    normalize_function_aligns(&mut parser);
    resolve_attr_groups(&mut parser)?;
    parser.module.upgrade_clang_arc_use();
    parser.module.retire_unused_clang_arc_use();
    let has_intrinsics = parser
        .module
        .functions
        .iter()
        .any(|(_, function)| parser.module.name(function.name).starts_with("llvm."));
    if has_intrinsics {
        let upgraded = upgrade_convert_fp16_intrinsics(&mut parser.module);
        if undefined.is_none() {
            upgraded?;
        }
    }
    if parser.drop_invalid_debug_info {
        parser.module.drop_invalid_debug_info(false);
        parser.module.drop_invalid_debug_records();
    }
    parser.module.renumber_unnamed_locals();
    parser.module.assign_unnamed_slots();
    parser.module.use_list_orders = parser.finalize_uselistorder();
    let parsed_metadata = parser.module.metadata.len();
    let mut written_declarations = Vec::new();
    // A call can name a variable, which has the use then.
    let mut variables: FastHashSet<FuncId> = FastHashSet::default();
    parser.implicit_functions.retain(|id, symbol| {
        let is_variable = parser
            .module
            .global_named(*symbol)
            .is_some_and(|id| parser.module.types.is_valid(parser.module.globals[id].ty));
        if is_variable {
            variables.insert(*id);
        }
        !is_variable
    });
    if has_intrinsics {
        written_declarations =
            written_intrinsic_declarations(&parser.module, &parser.implicit_functions);
        crate::struct_returns::upgrade_undeclared_struct_returns(
            &mut parser.module,
            parser.implicit_functions.keys().copied(),
        );
    }
    let mut unique_names = UniqueNames::default();
    let unmatched_intrinsics = if has_intrinsics {
        // LLParser's validateEndOfModule declares an intrinsic called before
        // any declaration once per call, from that call's own type.
        resolve_implicit_intrinsics(
            &mut parser.module,
            &mut parser.implicit_functions,
            &parser.implicit_spans,
            &mut unique_names,
        )?
    } else {
        Vec::new()
    };
    let mut undeclared = Vec::new();
    if has_intrinsics {
        crate::struct_returns::upgrade_struct_returns(&mut parser.module);
        undeclared = declared_intrinsics(&parser.module, &parser.implicit_functions);
    }
    let first_new = parser.module.functions.len();
    // The upgrade passes below rewrite intrinsic functions by name, so each
    // runs only when a function name has a spelling it rewrites. The names
    // are few; a search of the whole source per pass would read it 45 times.
    let mut intrinsic_names = String::new();
    if has_intrinsics {
        for (_, function) in parser.module.functions.iter() {
            let name = parser.module.name(function.name);
            if name.starts_with("llvm.") {
                intrinsic_names.push_str(name);
                intrinsic_names.push('\n');
            }
        }
    }
    if has_intrinsics
        && let Err(error) = upgrade_intrinsic_calls(&mut parser.module, &intrinsic_names)
    {
        // C++ upgrades last.
        let Some(undefined) = undefined else {
            return Err(error);
        };
        check_unmatched_intrinsics(&parser.module, unmatched_intrinsics)?;
        return Err(undefined);
    }
    // Both passes return at once when the module has nothing to upgrade; a
    // search of the source for that would cost more than the passes.
    upgrade_module_flags(&mut parser.module);
    upgrade_tbaa_metadata(&mut parser.module);
    strip_invalid_tbaa(&mut parser.module);
    parser.module.upgrade_alias_scope_domains();
    if parser.module.metadata.len() > parsed_metadata {
        // An upgrade adds nodes the module may have already.
        parser.module.uniquify_metadata();
    }
    if has_intrinsics {
        redeclare_upgraded_intrinsics(&mut parser.module, &written_declarations);
        remangle_intrinsic_declarations(&mut parser.module, &mut unique_names);
        free_intrinsic_names(
            &mut parser.module,
            &written_declarations,
            &variables,
            &mut unique_names,
        );
        upgrade_intrinsic_declarations(&mut parser.module);
        check_intrinsic_names(&parser.module)?;
        check_unmatched_intrinsics(&parser.module, unmatched_intrinsics)?;
    }
    if let Some(error) = undefined {
        return Err(error);
    }
    let implicit_functions = std::mem::take(&mut parser.implicit_functions);
    if !implicit_functions.is_empty() || !written_declarations.is_empty() {
        parser.module.assign_missing_function_order();
        order_new_declarations(
            &mut parser.module,
            implicit_functions,
            &written_declarations,
            &undeclared,
            first_new,
        );
    }
    if parser.drop_invalid_debug_info {
        parser.module.drop_invalid_debug_records();
    }
    parser.module.renumber_unnamed_locals();
    parser.module.assign_unnamed_slots();
    Ok(parser.module)
}

/// Upgrades the calls of the old intrinsics in `names`, the names of the
/// intrinsics of the module, one per line.
fn upgrade_intrinsic_calls(
    module: &mut Module,
    names: &str,
) -> core::result::Result<(), ParseError> {
    let declares = |spelling: &str| names.contains(spelling);
    upgrade_ctlz_signatures(module)?;
    if declares("llvm.flt.rounds")
        || declares("llvm.aarch64.neon.addp")
        || declares("llvm.aarch64.sve.rev")
        || declares("llvm.aarch64.sme.ftmopa")
        || declares("llvm.experimental.vector.reduce")
        || declares("llvm.wasm.laneselect")
        || declares("llvm.experimental.vp.strided")
    {
        upgrade_legacy_intrinsic_names(module);
    }
    if declares("bfdot") || declares("bfmmla") || declares("bfmlal") {
        upgrade_bf16_intrinsics(module);
    }
    if declares("llvm.masked.") {
        upgrade_masked_intrinsics(module)?;
    }
    if declares("llvm.va_")
        || declares("llvm.eh.typeid")
        || declares("llvm.experimental.vector.")
        || declares("llvm.powi")
        || declares("llvm.objectsize")
        || declares("llvm.var.annotation")
        || declares("llvm.ptr.annotation")
        || declares("llvm.annotation.")
    {
        upgrade_annotation_intrinsics(module);
    }
    if declares("llvm.lifetime") {
        upgrade_lifetime_intrinsics(module);
    }
    if declares("llvm.coro.end") {
        upgrade_coro_end_intrinsic(module);
    }
    if declares("llvm.objectsize") {
        upgrade_objectsize_intrinsics(module);
    }
    if declares("llvm.stackprotectorcheck") {
        remove_stackprotectorcheck(module);
    }
    if declares("llvm.vector.splice") || declares("llvm.experimental.vector.splice") {
        upgrade_vector_splice(module);
    }
    if declares("llvm.x86.avx512.mask3") {
        upgrade_x86_mask3_intrinsics(module);
    }
    if declares("llvm.experimental.stepvector")
        || declares("llvm.experimental.vector.partial.reduce.add")
        || declares("llvm.experimental.vector.reverse")
        || declares("llvm.invariant.group.barrier")
    {
        upgrade_experimental_names(module);
    }
    if declares("llvm.amdgcn.alignbit")
        || declares("llvm.amdgcn.ldexp")
        || declares("llvm.arm.neon.vclz")
        || declares("llvm.arm.neon.vcnt")
        || declares("llvm.aarch64.neon.ld")
        || declares("llvm.aarch64.neon.st")
        || declares("llvm.wasm.laneselect")
        || declares("llvm.wasm.dot")
        || declares("llvm.wasm.fma")
        || declares("llvm.wasm.fms")
        || declares(".thread.pointer")
    {
        upgrade_target_names(module);
    }
    if declares("llvm.amdgcn.") {
        upgrade_amdgpu_wmma(module);
        upgrade_amdgpu_atomics(module)?;
    }
    if declares("llvm.aarch64.sve") {
        crate::sve::upgrade_aarch64_intrinsics(module);
    }
    if declares("llvm.nvvm") {
        crate::nvvm::upgrade_nvvm_intrinsics(module)?;
    }
    if declares("llvm.x86.sse41.ptest") {
        upgrade_ptest_intrinsics(module);
    }
    if declares("llvm.mem") {
        upgrade_mem_intrinsics(module)?;
    }
    Ok(())
}

/// An intrinsic declaration as the module has it before the upgrades.
struct WrittenDeclaration {
    id: FuncId,
    name: Symbol,
    ty: TypeId,
    /// Its place among the functions.
    order: u32,
}

/// The intrinsics the module declares, in module order. Those LLParser
/// declares for a call are not among them.
fn written_intrinsic_declarations(
    module: &Module,
    implicit: &FastHashMap<FuncId, Symbol>,
) -> Vec<WrittenDeclaration> {
    let mut declarations: Vec<WrittenDeclaration> = module
        .functions
        .iter()
        .filter(|(id, function)| {
            function.is_declaration
                && module.types.is_valid(function.ty)
                && module.name(function.name).starts_with("llvm.")
                && !implicit.contains_key(id)
        })
        .map(|(id, function)| WrittenDeclaration {
            id,
            name: function.name,
            ty: function.ty,
            order: module.function_order_of(id),
        })
        .collect();
    declarations.sort_by_key(|declaration| (declaration.order, declaration.id.index()));
    declarations
}

fn overloads_of_replacement(
    module: &mut Module,
    declaration: &WrittenDeclaration,
) -> Option<Vec<TypeId>> {
    let Type::Function { ret, params, .. } = module.types.get(declaration.ty).clone() else {
        return None;
    };
    let name = module.interner.resolve(declaration.name);
    replacement_overloads(&mut module.types, name, ret, &params)
}

/// Gives what replaced an old declaration the type of the new intrinsic, as
/// `getOrInsertDeclaration` does, where the old one had other wrong types.
fn redeclare_upgraded_intrinsics(module: &mut Module, written: &[WrittenDeclaration]) {
    let mut old: Vec<(&WrittenDeclaration, Vec<TypeId>)> = Vec::new();
    for declaration in written {
        if let Some(overloads) = overloads_of_replacement(module, declaration) {
            old.push((declaration, overloads));
        }
    }
    if old.is_empty() {
        return;
    }
    let replaced = module.replaced_declarations();
    for (declaration, overloads) in old {
        let id = replaced.get(&declaration.id).copied();
        let id = id.unwrap_or(declaration.id);
        let function = &module.functions[id];
        if let Some(intrinsic) = Intrinsic::lookup(module.name(function.name))
            && intrinsic
                .match_signature(&module.types, function.ty)
                .is_err()
            && let Some(ty) = intrinsic.function_type(&mut module.types, &overloads)
        {
            module.redeclare_function(id, ty);
        }
    }
}

/// Renames the variables and aliases whose name an upgraded declaration took.
/// `variables` are not declarations, but what calls of a variable name.
fn free_intrinsic_names(
    module: &mut Module,
    written: &[WrittenDeclaration],
    variables: &FastHashSet<FuncId>,
    unique: &mut UniqueNames,
) {
    let mut taken: Vec<(GlobalId, FuncId)> = module
        .functions
        .iter()
        .filter(|(id, function)| {
            let name = module.name(function.name);
            function.is_declaration
                && module.types.is_valid(function.ty)
                && name.starts_with("llvm.")
                && !variables.contains(id)
        })
        .filter_map(|(id, function)| Some((module.global_named(function.name)?, id)))
        // A use of the function before its declaration left a placeholder.
        .filter(|(global, _)| module.types.is_valid(module.globals[*global].ty))
        .collect();
    if taken.is_empty() {
        return;
    }
    taken.sort_by_key(|(_, id)| id.index());
    // remangleIntrinsicFunction gives a variable another name than
    // getOrInsertDeclaration, which then fails an assertion (divergence
    // D-0026).
    let replaced = module.replaced_declarations();
    let mut remangled: FastHashSet<FuncId> = FastHashSet::default();
    for declaration in written {
        let name = module.name(declaration.name);
        let id = replaced.get(&declaration.id).copied();
        let id = id.unwrap_or(declaration.id);
        let is_same = Intrinsic::lookup(name).is_some_and(|intrinsic| {
            Intrinsic::lookup(module.name(module.functions[id].name)) == Some(intrinsic)
        });
        if is_same && overloads_of_replacement(module, declaration).is_none() {
            remangled.insert(id);
        }
    }
    for (global, id) in taken {
        let suffix = if remangled.contains(&id) {
            "renamed"
        } else {
            "invalid"
        };
        let name = format!("{}.{suffix}", module.name(module.functions[id].name));
        let name = unique.take(module, &name);
        module.rename_global(global, name);
    }
}

/// The undeclared intrinsics that got a declaration of the right type.
fn declared_intrinsics(
    module: &Module,
    implicit: &FastHashMap<FuncId, Symbol>,
) -> Vec<WrittenDeclaration> {
    implicit
        .keys()
        .map(|&id| (id, &module.functions[id]))
        .filter(|(_, function)| {
            module.types.is_valid(function.ty)
                && Intrinsic::lookup(module.name(function.name)).is_some_and(|intrinsic| {
                    let signature = intrinsic.match_signature(&module.types, function.ty);
                    signature.is_ok()
                })
        })
        .map(|(id, function)| WrittenDeclaration {
            id,
            name: function.name,
            ty: function.ty,
            order: module.function_order_of(id),
        })
        .collect()
}

/// Puts the declarations that the source does not have where C++ has them,
/// after the others. LLParser first declares the undeclared intrinsics, by
/// name. Then it goes over the functions in order and adds what replaces each
/// at the end, unless the module has a function of that name and type.
/// `declared` are the undeclared ones that are intrinsics now, as LLParser
/// declares them, and `first_new` is the first function that the upgrades made.
fn order_new_declarations(
    module: &mut Module,
    implicit: FastHashMap<FuncId, Symbol>,
    written: &[WrittenDeclaration],
    declared: &[WrittenDeclaration],
    first_new: usize,
) {
    let mut replacements: FastHashMap<FuncId, Vec<Replacement>> = FastHashMap::default();
    for replacement in module.take_replaced_functions() {
        let calls = replacements.entry(replacement.old).or_default();
        calls.push(replacement);
    }
    let places: FastHashMap<FuncId, u32> = written
        .iter()
        .map(|declaration| (declaration.id, declaration.order))
        .collect();
    let mut implicit: Vec<(FuncId, Symbol)> = implicit.into_iter().collect();
    implicit.sort_by(|(left, left_name), (right, right_name)| {
        let names = module.name(*left_name).cmp(module.name(*right_name));
        names.then(right.index().cmp(&left.index()))
    });
    let is_replaced = |declaration: &WrittenDeclaration| {
        let function = &module.functions[declaration.id];
        function.name != declaration.name || function.ty != declaration.ty
    };
    // The second pass also replaces what the first one declared.
    let again: FastHashSet<FuncId> = declared
        .iter()
        .filter(|declaration| is_replaced(declaration))
        .map(|declaration| declaration.id)
        .collect();
    let (again, mut order): (Vec<FuncId>, Vec<FuncId>) = implicit
        .into_iter()
        .map(|(id, _)| id)
        .partition(|id| again.contains(id));
    let replaced = written
        .iter()
        .filter(|declaration| is_replaced(declaration));
    order.extend(replaced.map(|declaration| declaration.id));
    order.extend(again);
    let to_move: FastHashSet<FuncId> = order.iter().copied().collect();
    let mut seen: FastHashSet<FuncId> = FastHashSet::default();
    for id in order {
        // One upgrade can replace what an earlier one made.
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if !module.types.is_valid(module.functions[id].ty) {
                // C++ walks the uses newest first. Those before the
                // declaration are the oldest, and their order was reversed
                // when the declaration took them from a forward reference.
                let mut calls = replacements.remove(&id).unwrap_or_default();
                let place = places.get(&id).copied().unwrap_or(0);
                calls.sort_by_key(|replacement| {
                    let caller = replacement.caller;
                    let caller = caller.map_or(u32::MAX, |id| module.function_order_of(id));
                    if caller < place {
                        (true, caller, replacement.call)
                    } else {
                        (false, u32::MAX - caller, u32::MAX - replacement.call)
                    }
                });
                pending.extend(calls.iter().rev().map(|replacement| replacement.new));
            } else if to_move.contains(&id) || id.index() >= first_new {
                module.move_function_to_end(id);
            }
        }
    }
}

/// The name of an intrinsic's declaration with the type of `function`, when
/// that is a valid one.
fn canonical_intrinsic_name(module: &Module, function: &Function) -> Option<MangledName> {
    if !module.types.is_valid(function.ty) {
        return None;
    }
    let intrinsic = Intrinsic::lookup(module.name(function.name))?;
    let overloads = intrinsic.match_signature(&module.types, function.ty).ok()?;
    Some(intrinsic.mangled_name(&module.types, &overloads))
}

/// Makes one attribute group of the attributes written at a global, function
/// or call, as LLParser's `validateEndOfModule` does: the groups, in their
/// order, override what is written in place.
struct AttributeCombiner {
    used: FastHashSet<u32>,
    cursor: u64,
    wrapped: bool,
    combined: FastHashMap<(Vec<u32>, String), Option<u32>>,
    /// The new groups by the hash of their text: equal ones are one group.
    by_text: FastHashMap<u64, u32>,
    /// The keys of the attributes of a group that attributes in place meet.
    keys: FastHashMap<u32, FastHashSet<String>>,
}

impl AttributeCombiner {
    fn new(module: &Module, referenced: &FastHashSet<u32>) -> Self {
        // Combined groups take ids above the largest written one; when that
        // is u32::MAX (`#4294967295` is valid), they take the lowest free
        // ids. Ids are renumbered when printed, so only their uniqueness
        // matters: a use of a group that is not defined must not find one.
        let defined = module.attr_groups().iter().map(|(id, _)| *id);
        let used: FastHashSet<u32> = defined.chain(referenced.iter().copied()).collect();
        let largest = used.iter().max();
        Self {
            cursor: largest.map_or(0, |id| u64::from(*id) + 1),
            wrapped: false,
            used,
            combined: FastHashMap::default(),
            by_text: FastHashMap::default(),
            keys: FastHashMap::default(),
        }
    }

    /// The attributes in place that `group` does not override.
    fn not_overridden<'a>(
        &mut self,
        module: &Module,
        group: u32,
        inline: &[&'a Attribute],
    ) -> Vec<&'a Attribute> {
        let keys = self.keys.entry(group).or_insert_with(|| {
            let text = module.attr_group_text(group).unwrap_or_default();
            let keys = split_attribute_body(text).into_iter().map(attribute_key);
            keys.map(str::to_string).collect()
        });
        let overridden = |attr: &Attribute| {
            let text = attr.0.trim();
            // These meet in one `memory` attribute, or say nothing.
            !is_memory_attribute(text)
                && !crate::attrs::is_absent_vscale_range(text)
                && keys.contains(attribute_key(text))
        };
        let inline = inline.iter().copied();
        inline.filter(|attr| !overridden(attr)).collect()
    }

    fn next_group(&mut self) -> Option<u32> {
        loop {
            if self.cursor > u64::from(u32::MAX) {
                if self.wrapped {
                    return None;
                }
                self.wrapped = true;
                self.cursor = 0;
            }
            let id = self.cursor as u32;
            self.cursor += 1;
            if self.used.insert(id) {
                return Some(id);
            }
        }
    }

    /// The group with the attributes of `inline` and then of `groups`, or
    /// `None` when that is no attribute at all.
    fn combine(
        &mut self,
        module: &mut Module,
        mut groups: Vec<u32>,
        inline: &[Attribute],
    ) -> core::result::Result<Option<u32>, String> {
        // LLParser ignores a group that is not defined.
        groups.retain(|id| module.attr_group_position(*id).is_some());
        // A group reference alone keeps the group: it is already canonical,
        // and copying it per use would cost uses x group size.
        if inline.is_empty()
            && let [] | [_] = groups.as_slice()
        {
            return Ok(groups.first().copied());
        }
        // Many functions can each have an attribute of their own that the one
        // group overrides: merging them would cost functions x group size.
        let mut inline: Vec<&Attribute> = inline.iter().collect();
        if !inline.is_empty()
            && !groups.is_empty()
            && let Some(group) = self.combine(module, groups.clone(), &[])?
        {
            inline = self.not_overridden(module, group, &inline);
            if inline.is_empty() {
                return Ok(Some(group));
            }
        }
        // `align 8` is one attribute: the spelling of a group has no space.
        let inline_text = inline
            .iter()
            .map(|attr| normalize_group_attribute(Attribute(attr.0.trim().to_string())).0)
            .collect::<Vec<_>>()
            .join(" ");
        let key = (groups, inline_text);
        if let Some(&group) = self.combined.get(&key) {
            return Ok(group);
        }
        let mut text = key.1.clone();
        for id in &key.0 {
            text.push(' ');
            text.push_str(module.attr_group_text(*id).unwrap_or_default());
        }
        let mut keywords = Vec::new();
        let mut strings = Vec::new();
        for attr in split_attribute_body(&text)
            .into_iter()
            .map(|part| Attribute(part.to_string()))
        {
            if attr.0.trim_start().starts_with('"') {
                strings.push(attr);
            } else {
                keywords.push(attr);
            }
        }
        // A stable sort: of two strings with one key, the later one wins.
        strings.sort_by(|a, b| crate::attrs::compare_string_attributes(&a.0, &b.0));
        keywords.extend(strings);
        let body = canonicalize_attribute_group(&keywords).text;
        let hash = {
            let mut hasher = FastHasher::default();
            body.hash(&mut hasher);
            hasher.finish()
        };
        let known = self.by_text.get(&hash).copied();
        let group = if body.is_empty() {
            None
        } else if known.is_some_and(|id| module.attr_group_text(id) == Some(&body)) {
            known
        } else {
            let id = self
                .next_group()
                .ok_or_else(|| "too many attribute groups".to_string())?;
            module.push_attr_group(id, body);
            self.by_text.insert(hash, id);
            Some(id)
        };
        self.combined.insert(key, group);
        Ok(group)
    }
}

/// Gives every global, function and call at most one attribute group.
fn resolve_attr_groups(parser: &mut Parser<'_>) -> core::result::Result<(), ParseError> {
    let globals = std::mem::take(&mut parser.pending_global_attr_groups);
    let functions = std::mem::take(&mut parser.pending_attr_lists);
    let undefined = parser
        .referenced_attr_groups
        .iter()
        .any(|id| parser.module.attr_group_position(*id).is_none());
    if globals.is_empty() && functions.is_empty() && !undefined {
        return Ok(());
    }
    let mut combiner = AttributeCombiner::new(&parser.module, &parser.referenced_attr_groups);
    if undefined {
        // A group that nothing defines adds nothing.
        let ids: Vec<GlobalId> = parser.module.globals.iter().map(|(id, _)| id).collect();
        for id in ids {
            let group = parser.module.globals[id].attr_group;
            if group.is_some_and(|group| parser.module.attr_group_position(group).is_none()) {
                parser.module.globals[id].attr_group = None;
            }
        }
    }
    for (global, groups, inline) in globals {
        let group = combiner
            .combine(&mut parser.module, groups, &inline)
            .map_err(|message| parser.error(message))?;
        parser.module.globals[global].attr_group = group;
    }
    let functions: Vec<FuncId> = if undefined {
        parser.module.functions.iter().map(|(id, _)| id).collect()
    } else {
        functions
    };
    for id in functions {
        // Taken out, because a combined group is added to the module.
        let mut attrs = std::mem::take(&mut parser.module.functions[id].attrs);
        combine_attribute_list(&mut combiner, &mut parser.module, &mut attrs)
            .map_err(|message| parser.error(message))?;
        parser.module.functions[id].attrs = attrs;
        let mut insts = std::mem::take(&mut parser.module.functions[id].insts);
        let mut result = Ok(());
        for inst in insts.values_mut() {
            if let InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. } = &mut inst.kind
                && !data.attrs.is_empty()
            {
                result = combine_attribute_list(&mut combiner, &mut parser.module, &mut data.attrs);
                if result.is_err() {
                    break;
                }
            }
        }
        parser.module.functions[id].insts = insts;
        result.map_err(|message| parser.error(message))?;
    }
    Ok(())
}

fn combine_attribute_list(
    combiner: &mut AttributeCombiner,
    module: &mut Module,
    attrs: &mut Arc<Vec<Attribute>>,
) -> core::result::Result<(), String> {
    let mut groups = Vec::new();
    let mut inline = Vec::new();
    for attr in attrs.iter() {
        match attr.0.strip_prefix('#').map(str::parse) {
            Some(Ok(id)) => groups.push(id),
            _ => inline.push(attr.clone()),
        }
    }
    let group = combiner.combine(module, groups, &inline)?;
    *attrs = match group {
        Some(id) => into_attributes(vec![group_reference_attribute(id)]),
        None => empty_attributes(),
    };
    Ok(())
}

/// LLParser's `getTypeString`, for the message of the error that ends the
/// parse. Types can hold each other in ways that make the text exponential, so
/// a very long one is cut.
fn llparser_type_string(types: &crate::ty::TypeTable, ty: TypeId) -> String {
    types
        .display_bounded(ty, crate::ty::MESSAGE_TYPE_LIMIT)
        .to_string()
}

pub fn mangle_type(types: &crate::ty::TypeTable, ty: TypeId) -> String {
    let mut out = String::new();
    push_mangled_type(types, ty, &mut out);
    out
}

/// Appends what `mangle_type` returns, and tells whether a struct without a
/// name is in it. Such a name fits several types: see [`UniqueNames`].
pub(crate) fn push_mangled_type(
    types: &crate::ty::TypeTable,
    ty: TypeId,
    out: &mut String,
) -> bool {
    enum Item {
        Type(TypeId),
        Text(&'static str),
        U64(u64),
    }
    let mut has_unnamed = false;
    let mut stack = Vec::with_capacity(8);
    stack.push(Item::Type(ty));
    while let Some(item) = stack.pop() {
        match item {
            Item::Type(ty) => match types.get(ty) {
                Type::Void => out.push_str("isVoid"),
                Type::Metadata => out.push_str("Metadata"),
                Type::Int(bits) => {
                    out.push('i');
                    write_u64(out, u64::from(*bits));
                }
                Type::Byte(bits) => {
                    out.push('b');
                    write_u64(out, u64::from(*bits));
                }
                Type::Float(kind) => out.push_str(match kind {
                    FloatKind::Half => "f16",
                    FloatKind::BFloat => "bf16",
                    FloatKind::Float => "f32",
                    FloatKind::Double => "f64",
                    FloatKind::X86Fp80 => "f80",
                    FloatKind::Fp128 => "f128",
                    FloatKind::PpcFp128 => "ppcf128",
                }),
                Type::Pointer(addrspace) => {
                    out.push('p');
                    write_u64(out, u64::from(*addrspace));
                }
                Type::Array { elem, len } => {
                    out.push('a');
                    write_u64(out, *len);
                    stack.push(Item::Type(*elem));
                }
                Type::Vector {
                    elem,
                    len,
                    scalable,
                } => {
                    if *scalable {
                        out.push_str("nx");
                    }
                    out.push('v');
                    write_u64(out, u64::from(*len));
                    stack.push(Item::Type(*elem));
                }
                Type::Struct {
                    name: Some(name), ..
                } => {
                    out.push_str("s_");
                    if is_unnamed_struct(name) {
                        has_unnamed = true;
                    } else {
                        out.push_str(struct_name(name));
                    }
                    out.push('s');
                }
                Type::Struct { fields, .. } => {
                    out.push_str("sl_");
                    stack.push(Item::Text("s"));
                    for field in fields.iter().rev() {
                        stack.push(Item::Type(*field));
                    }
                }
                Type::Target { name, types, ints } => {
                    out.push('t');
                    out.push_str(name);
                    stack.push(Item::Text("t"));
                    for int in ints.iter().rev() {
                        stack.push(Item::U64(u64::from(*int)));
                        stack.push(Item::Text("_"));
                    }
                    for param in types.iter().rev() {
                        stack.push(Item::Type(*param));
                        stack.push(Item::Text("_"));
                    }
                }
                Type::Function {
                    ret,
                    params,
                    varargs,
                } => {
                    out.push_str("f_");
                    stack.push(Item::Text("f"));
                    if *varargs {
                        stack.push(Item::Text("vararg"));
                    }
                    for param in params.iter().rev() {
                        stack.push(Item::Type(*param));
                    }
                    stack.push(Item::Type(*ret));
                }
                Type::Label | Type::Token | Type::X86Mmx | Type::Opaque => {}
            },
            Item::Text(text) => out.push_str(text),
            Item::U64(value) => write_u64(out, value),
        }
    }
    has_unnamed
}

/// The key of the struct that a `%` token names: `%"7"` is not `%7`.
fn struct_token_key(name: Cow<'_, str>, numeric: bool) -> Cow<'_, str> {
    if numeric || !name.starts_with(|first: char| first.is_ascii_digit()) {
        return name;
    }
    Cow::Owned(struct_key(&name).into_owned())
}

/// Whether the target type has `TargetExtType::HasZeroInit`.
fn target_has_zero(name: &str) -> bool {
    match name {
        "aarch64.svcount" | "riscv.vector.tuple" | "wasm.funcref" | "wasm.externref" => true,
        "spirv.Image"
        | "spirv.SignedImage"
        | "spirv.Type"
        | "spirv.IntegralConstant"
        | "spirv.Literal"
        | "spirv.Padding" => false,
        _ => name.starts_with("spirv."),
    }
}

/// Whether a struct type with this name was written without one. It is
/// numbered then.
fn is_unnamed_struct(name: &str) -> bool {
    name.starts_with(crate::ty::UNNAMED_TYPE_PREFIX)
        || !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

/// Returns the number of bytes at the start of `text` that spell the mangled
/// form of `ty`, or `None` if `text` does not start with it.
///
/// This is `mangle_type` without the allocation: legacy intrinsic names are
/// matched against the name they already contain, so a pointee type that the
/// name never mentions is never expanded.
pub fn mangle_type_matches(types: &crate::ty::TypeTable, ty: TypeId, text: &str) -> Option<usize> {
    enum Item {
        Type(TypeId),
        Text(&'static str),
        U64(u64),
        StructFields(TypeId, usize),
        FunctionParams(TypeId, usize),
        TargetTypes(TypeId, usize),
        TargetInts(TypeId, usize),
    }
    fn consume(text: &str, pos: &mut usize, part: &str) -> Option<()> {
        if text[*pos..].starts_with(part) {
            *pos += part.len();
            Some(())
        } else {
            None
        }
    }
    fn consume_u64(text: &str, pos: &mut usize, value: u64) -> Option<()> {
        let mut digits = String::new();
        write_u64(&mut digits, value);
        consume(text, pos, &digits)
    }
    let mut pos = 0;
    let mut stack = Vec::with_capacity(8);
    stack.push(Item::Type(ty));
    while let Some(item) = stack.pop() {
        match item {
            Item::Type(ty) => match types.get(ty) {
                Type::Void => consume(text, &mut pos, "isVoid")?,
                Type::Metadata => consume(text, &mut pos, "Metadata")?,
                Type::Int(bits) => {
                    consume(text, &mut pos, "i")?;
                    consume_u64(text, &mut pos, u64::from(*bits))?;
                }
                Type::Byte(bits) => {
                    consume(text, &mut pos, "b")?;
                    consume_u64(text, &mut pos, u64::from(*bits))?;
                }
                Type::Float(kind) => consume(
                    text,
                    &mut pos,
                    match kind {
                        FloatKind::Half => "f16",
                        FloatKind::BFloat => "bf16",
                        FloatKind::Float => "f32",
                        FloatKind::Double => "f64",
                        FloatKind::X86Fp80 => "f80",
                        FloatKind::Fp128 => "f128",
                        FloatKind::PpcFp128 => "ppcf128",
                    },
                )?,
                Type::Pointer(addrspace) => {
                    consume(text, &mut pos, "p")?;
                    consume_u64(text, &mut pos, u64::from(*addrspace))?;
                }
                Type::Array { elem, len } => {
                    consume(text, &mut pos, "a")?;
                    consume_u64(text, &mut pos, *len)?;
                    stack.push(Item::Type(*elem));
                }
                Type::Vector {
                    elem,
                    len,
                    scalable,
                } => {
                    if *scalable {
                        consume(text, &mut pos, "nx")?;
                    }
                    consume(text, &mut pos, "v")?;
                    consume_u64(text, &mut pos, u64::from(*len))?;
                    stack.push(Item::Type(*elem));
                }
                Type::Struct {
                    name: Some(name), ..
                } => {
                    consume(text, &mut pos, "s_")?;
                    consume(text, &mut pos, struct_name(name))?;
                    consume(text, &mut pos, "s")?;
                }
                Type::Struct { .. } => {
                    consume(text, &mut pos, "sl_")?;
                    stack.push(Item::Text("s"));
                    stack.push(Item::StructFields(ty, 0));
                }
                Type::Target { name, .. } => {
                    consume(text, &mut pos, "t")?;
                    consume(text, &mut pos, name)?;
                    stack.push(Item::Text("t"));
                    stack.push(Item::TargetInts(ty, 0));
                    stack.push(Item::TargetTypes(ty, 0));
                }
                Type::Function { ret, varargs, .. } => {
                    consume(text, &mut pos, "f_")?;
                    stack.push(Item::Text("f"));
                    if *varargs {
                        stack.push(Item::Text("vararg"));
                    }
                    stack.push(Item::FunctionParams(ty, 0));
                    stack.push(Item::Type(*ret));
                }
                Type::Label | Type::Token | Type::X86Mmx | Type::Opaque => {}
            },
            Item::Text(part) => consume(text, &mut pos, part)?,
            Item::U64(value) => consume_u64(text, &mut pos, value)?,
            Item::StructFields(ty, index) => {
                let Type::Struct { fields, .. } = types.get(ty) else {
                    return None;
                };
                if let Some(&field) = fields.get(index) {
                    stack.push(Item::StructFields(ty, index + 1));
                    stack.push(Item::Type(field));
                }
            }
            Item::FunctionParams(ty, index) => {
                let Type::Function { params, .. } = types.get(ty) else {
                    return None;
                };
                if let Some(&param) = params.get(index) {
                    stack.push(Item::FunctionParams(ty, index + 1));
                    stack.push(Item::Type(param));
                }
            }
            Item::TargetTypes(ty, index) => {
                let Type::Target { types: params, .. } = types.get(ty) else {
                    return None;
                };
                if let Some(&param) = params.get(index) {
                    stack.push(Item::TargetTypes(ty, index + 1));
                    stack.push(Item::Type(param));
                    stack.push(Item::Text("_"));
                }
            }
            Item::TargetInts(ty, index) => {
                let Type::Target { ints, .. } = types.get(ty) else {
                    return None;
                };
                if let Some(&value) = ints.get(index) {
                    stack.push(Item::TargetInts(ty, index + 1));
                    stack.push(Item::U64(u64::from(value)));
                    stack.push(Item::Text("_"));
                }
            }
        }
    }
    Some(pos)
}

fn take_align(text: &mut String) -> Option<u64> {
    let mut offset = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut depth = 0usize;
    while offset < text.len() {
        let ch = text[offset..].chars().next().unwrap();
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            offset += ch.len_utf8();
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                offset += 1;
                continue;
            }
            '(' => {
                depth += 1;
                offset += 1;
                continue;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                offset += 1;
                continue;
            }
            _ => {}
        }
        if depth == 0 && text[offset..].starts_with("align") {
            let start = offset;
            let end = start + "align".len();
            let boundary = text[..start]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
                && text[end..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_whitespace() || ch == '=');
            if boundary {
                let mut cursor = end;
                while text[cursor..].starts_with(char::is_whitespace) {
                    cursor += text[cursor..].chars().next().unwrap().len_utf8();
                }
                if text[cursor..].starts_with('=') {
                    cursor += 1;
                    while text[cursor..].starts_with(char::is_whitespace) {
                        cursor += text[cursor..].chars().next().unwrap().len_utf8();
                    }
                }
                let digits_start = cursor;
                while text[cursor..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_digit())
                {
                    cursor += 1;
                }
                if let Ok(value) = text[digits_start..cursor].parse() {
                    let mut remove_end = cursor;
                    while text[remove_end..].starts_with(char::is_whitespace) {
                        remove_end += text[remove_end..].chars().next().unwrap().len_utf8();
                    }
                    text.replace_range(start..remove_end, "");
                    return Some(value);
                }
            }
        }
        offset += ch.len_utf8();
    }
    None
}

/// Moves the `align` of attribute groups to the alignment of the functions
/// that use them. What else uses such a group has the attribute in place then,
/// for [`resolve_attr_groups`] to make a group of.
fn normalize_function_aligns(parser: &mut Parser<'_>) {
    let module = &mut parser.module;
    if !module
        .attr_groups()
        .iter()
        .any(|(_, text)| text.contains("align"))
    {
        return;
    }
    let mut group_aligns: FastHashMap<u32, u64> = FastHashMap::default();
    let mut empty_groups: FastHashSet<u32> = FastHashSet::default();
    module.update_attr_groups_preserving_types(|groups| {
        for (id, text) in groups.iter_mut() {
            if let Some(align) = take_align(text) {
                group_aligns.insert(*id, align);
            }
            *text = text.trim().to_string();
            if text.is_empty() {
                empty_groups.insert(*id);
            }
        }
        if !empty_groups.is_empty() {
            groups.retain(|(id, _)| !empty_groups.contains(id));
        }
    });
    if group_aligns.is_empty() {
        return;
    }
    let last_align = |groups: &[u32]| {
        let aligns = groups.iter().filter_map(|group| group_aligns.get(group));
        aligns.copied().next_back().map(alignment_attribute)
    };
    let pending = &mut parser.pending_global_attr_groups;
    let mut combined: FastHashSet<GlobalId> = FastHashSet::default();
    for (global, groups, inline) in pending.iter_mut() {
        combined.insert(*global);
        inline.extend(last_align(groups));
    }
    for (id, global) in module.globals.iter() {
        if let Some(group) = global.attr_group
            && !combined.contains(&id)
            && let Some(align) = last_align(&[group])
        {
            pending.push((id, vec![group], vec![align]));
        }
    }
    let pending: FastHashSet<FuncId> = parser.pending_attr_lists.iter().copied().collect();
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in ids {
        let function = &mut module.functions[id];
        // The attributes of groups come after those in place.
        let mut align = None;
        let mut group_align = None;
        let attrs = Arc::make_mut(&mut function.attrs);
        attrs.retain(|attr| {
            let text = attr.0.trim();
            if let Some(group) = text.strip_prefix('#').and_then(|id| id.parse().ok()) {
                group_align = group_aligns.get(&group).copied().or(group_align);
                return !empty_groups.contains(&group);
            }
            let Some(value) = text.strip_prefix("align ") else {
                return true;
            };
            align = value.trim().parse().ok();
            align.is_none()
        });
        if let Some(group) = function.attr_group() {
            group_align = group_aligns.get(&group).copied().or(group_align);
            if empty_groups.contains(&group) {
                function.set_attr_group(None);
            }
        }
        let align = group_align.or(align);
        if align.is_some() {
            function.set_align(align);
        }
        // A call keeps the attribute, and the verifier rejects it there.
        let mut moved = false;
        for inst in function.insts.values_mut() {
            let (InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. }) = &mut inst.kind
            else {
                continue;
            };
            let groups = data.attrs.iter();
            let groups = groups.filter_map(|attr| attr.0.strip_prefix('#')?.parse().ok());
            if let Some(align) = last_align(&groups.collect::<Vec<_>>()) {
                Arc::make_mut(&mut data.attrs).push(align);
                moved = true;
            }
        }
        if moved && !pending.contains(&id) {
            parser.pending_attr_lists.push(id);
        }
    }
}

#[inline]
fn hash_metadata_operands(operands: &[MetadataOperand]) -> u64 {
    let mut hasher = FastHasher::default();
    operands.hash(&mut hasher);
    hasher.finish()
}

#[inline]
/// Hashes a non-distinct debug node or location for the parser's cache, or
/// returns `None` for any other entry.
fn hash_debug_entry(metadata: &Metadata) -> Option<u64> {
    let mut hasher = FastHasher::default();
    match metadata {
        Metadata::Debug(node) if !node.distinct => node.kind.hash(&mut hasher),
        Metadata::Location {
            distinct: false,
            location,
        } => location.hash(&mut hasher),
        _ => return None,
    }
    Some(hasher.finish())
}

const LOCAL_CACHE_LEN: usize = 256;

#[derive(Clone, Copy, Default)]
struct LocalCacheEntry {
    key: u64,
    local: u32,
    generation: u32,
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
    // The map's low hash bits must see the suffix, which lives above byte 0.
    key ^= key >> 30;
    key = key.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    key ^= key >> 27;
    key = key.wrapping_mul(0x94d0_49bb_1331_11eb);
    key ^= key >> 31;
    Some(key)
}

#[inline]
fn local_cache_index(key: u64) -> usize {
    let mixed = key.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23);
    (mixed as usize) & (LOCAL_CACHE_LEN - 1)
}

#[derive(Clone, Debug, PartialEq)]
enum TokenKind<'a> {
    Local(Cow<'a, str>),
    Global(Cow<'a, str>),
    Comdat(Cow<'a, str>),
    Meta(Cow<'a, str>),
    MetaStr(Cow<'a, [u8]>),
    AttrGroup(u32),
    DbgRecord(Cow<'a, str>),
    Ident(Cow<'a, str>),
    /// An integer, in two's complement. `Token::negative` tells whether it is
    /// signed.
    Int(u128),
    /// An integer of more than 128 bits, or a hexadecimal zero, which has the
    /// width of its digits: see [`apsint`].
    WideInt(&'a str),
    Float(Cow<'a, str>),
    Str(Cow<'a, [u8]>),
    CStr(Cow<'a, [u8]>),
    Punct(char),
    Ellipsis,
    /// `lltok::Error`: text that no token starts with. No construct takes it,
    /// so the parser reports what it expected there.
    Invalid,
    /// The end of the input, or an error of the lexer.
    Eof,
}

#[derive(Clone, Debug)]
struct Token<'a> {
    kind: TokenKind<'a>,
    span: Span,
    quoted: bool,
    numeric: bool,
    negative: bool,
}

struct Lexer<'a> {
    /// The source, for the words in it. If that is not UTF-8, each byte that
    /// is not ASCII is another one here: `bytes` has what a string holds.
    source: &'a str,
    bytes: &'a [u8],
    pos: usize,
    /// The last number that did not fit. See [`Lexer::read_id`].
    number_error: Option<Error>,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            bytes: source.as_bytes(),
            pos: 0,
            number_error: None,
        }
    }

    #[cfg(test)]
    fn tokenize(mut self) -> Result<Vec<Token<'a>>> {
        let mut tokens = Vec::with_capacity(self.bytes.len() / 8);
        while let Some(token) = self.next_token()? {
            tokens.push(token);
        }
        tokens.push(self.eof_token());
        Ok(tokens)
    }

    // A hint for `Parser::ensure`, which is inlined in every hot caller.
    #[inline]
    fn next_token(&mut self) -> Result<Option<Token<'a>>> {
        while self.pos < self.bytes.len() {
            let start = self.pos;
            let byte = self.bytes[self.pos];
            match byte {
                // As in LLLexer, a line end or a NUL is white space.
                b' ' | b'\t' | b'\r' | b'\n' | b'\0' => self.pos += 1,
                // As in LLLexer, either line end ends the comment.
                b';' => {
                    self.read_bytes_while(|byte| byte != b'\n' && byte != b'\r');
                }
                b'/' if self.peek_byte_at(1) == Some(b'*') => {
                    self.pos += 2;
                    self.skip_block_comment(start)?;
                }
                b'%' | b'@' => {
                    self.pos += 1;
                    let Some(name) = self.read_sigil_name(start)? else {
                        return Ok(Some(self.token(TokenKind::Invalid, start)));
                    };
                    let kind = if byte == b'%' {
                        TokenKind::Local(name)
                    } else {
                        TokenKind::Global(name)
                    };
                    return Ok(Some(self.sigil_token(kind, start)));
                }
                b'!' => {
                    self.pos += 1;
                    if self.peek_byte() == Some(b'"') {
                        let bytes = self.read_quoted(start + 1, "string constant")?;
                        return Ok(Some(self.token(TokenKind::MetaStr(bytes), start)));
                    }
                    let is_number = self.peek_byte().is_some_and(|byte| byte.is_ascii_digit());
                    let name = if is_number {
                        self.read_while(|byte| byte.is_ascii_digit())
                    } else {
                        self.read_while(is_metadata_name_char)
                    };
                    // A number may go on, as in `!0x1`: it is read apart.
                    if name.is_empty() || is_number && self.peek_byte().is_some_and(is_ident_char) {
                        self.pos = start + 1;
                        return Ok(Some(self.token(TokenKind::Punct('!'), start)));
                    }
                    return Ok(Some(self.meta_token(Cow::Borrowed(name), start)));
                }
                b'$' => {
                    self.pos += 1;
                    if self.peek_byte() == Some(b'"') {
                        let name = self.read_quoted_name(start, "COMDAT variable name")?;
                        return Ok(Some(self.token(TokenKind::Comdat(name), start)));
                    }
                    // Only a label, as in `$1:`, may have a digit here.
                    let name = self.read_while(is_ident_char);
                    if !name.starts_with(|first: char| !first.is_ascii_digit())
                        && self.peek_byte() != Some(b':')
                    {
                        return Ok(Some(self.token(TokenKind::Invalid, start)));
                    }
                    return Ok(Some(
                        self.token(TokenKind::Comdat(Cow::Borrowed(name)), start),
                    ));
                }
                b'#' => {
                    self.pos += 1;
                    if self
                        .peek_byte()
                        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                    {
                        let name = Cow::Borrowed(self.read_while(is_ident_char));
                        return Ok(Some(self.token(TokenKind::DbgRecord(name), start)));
                    }
                    let kind = match self.read_id(start).parse() {
                        Ok(number) => TokenKind::AttrGroup(number),
                        Err(_) => TokenKind::Invalid,
                    };
                    return Ok(Some(self.token(kind, start)));
                }
                b'"' => {
                    let bytes = self.read_quoted(start, "string constant")?;
                    return Ok(Some(self.token(TokenKind::Str(bytes), start)));
                }
                b'c' if self.peek_byte_at(1) == Some(b'"') => {
                    self.pos += 1;
                    let bytes = self.read_quoted(start + 1, "string constant")?;
                    return Ok(Some(self.token(TokenKind::CStr(bytes), start)));
                }
                b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'<' | b'>' | b',' | b'=' | b':'
                | b'*' | b'|' | b'^' => {
                    self.pos += 1;
                    return Ok(Some(self.token(TokenKind::Punct(byte as char), start)));
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => return self.read_word(start),
                b'0'..=b'9' => return self.read_number(start),
                b'-' if self.peek_byte_at(1).is_some_and(|b| b.is_ascii_digit()) => {
                    return self.read_number(start);
                }
                b'-' | b'+' | b'.' => return self.read_signed(start).map(Some),
                _ => {
                    self.pos += 1;
                    return Ok(Some(self.token(TokenKind::Invalid, start)));
                }
            }
        }
        Ok(None)
    }

    /// `LLLexer::SkipCComment`. It takes the byte after a `*` with it, so
    /// `**/` does not end a comment.
    fn skip_block_comment(&mut self, start: usize) -> Result<()> {
        while let Some(byte) = self.peek_byte() {
            self.pos += 1;
            if byte == b'*' {
                self.pos += 1;
                if self.bytes.get(self.pos - 1) == Some(&b'/') {
                    return Ok(());
                }
            }
        }
        self.pos = self.bytes.len();
        Err(Error::parse_at(
            "unterminated comment",
            Span::new(start, self.pos),
        ))
    }

    fn token(&self, kind: TokenKind<'a>, start: usize) -> Token<'a> {
        Token {
            kind,
            span: Span::new(start, self.pos),
            quoted: false,
            numeric: false,
            negative: false,
        }
    }

    #[inline(always)]
    fn sigil_token(&self, kind: TokenKind<'a>, start: usize) -> Token<'a> {
        // A name that starts with a digit has only digits.
        let first = self.bytes.get(start + 1).copied().unwrap_or(0);
        Token {
            kind,
            span: Span::new(start, self.pos),
            quoted: first == b'"',
            numeric: first.is_ascii_digit(),
            negative: false,
        }
    }

    fn meta_token(&self, name: Cow<'a, str>, start: usize) -> Token<'a> {
        let quoted = self.bytes.get(start + 1) == Some(&b'"');
        let numeric = self
            .bytes
            .get(start + 1)
            .is_some_and(|byte| byte.is_ascii_digit());
        Token {
            kind: TokenKind::Meta(name),
            span: Span::new(start, self.pos),
            quoted,
            numeric,
            negative: false,
        }
    }

    fn eof_token(&self) -> Token<'a> {
        Token {
            kind: TokenKind::Eof,
            span: Span::point(self.bytes.len()),
            quoted: false,
            numeric: false,
            negative: false,
        }
    }

    #[inline(always)]
    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    #[inline(always)]
    fn peek_byte_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    /// Moves past the bytes that `predicate` holds for.
    #[inline(always)]
    fn read_bytes_while(&mut self, predicate: impl Fn(u8) -> bool) {
        let bytes = self.bytes;
        let mut pos = self.pos;
        while pos < bytes.len() && predicate(bytes[pos]) {
            pos += 1;
        }
        self.pos = pos;
    }

    #[inline(always)]
    fn read_while(&mut self, predicate: impl Fn(u8) -> bool) -> &'a str {
        let start = self.pos;
        self.read_bytes_while(predicate);
        &self.source[start..self.pos]
    }

    /// The name after a `%` or `@`: `LLLexer::LexVar`.
    #[inline(always)]
    fn read_sigil_name(&mut self, start: usize) -> Result<Option<Cow<'a, str>>> {
        let name = match self.peek_byte() {
            Some(b'"') => {
                return self
                    .read_quoted_name(start, "global variable name")
                    .map(Some);
            }
            Some(b'0'..=b'9') => return Ok(Some(self.read_id(start))),
            _ => self.read_while(is_ident_char),
        };
        Ok((!name.is_empty()).then_some(Cow::Borrowed(name)))
    }

    /// The digits of a number that names something: `LLLexer::LexUIntID`.
    ///
    /// It takes the low 32 bits of a number that has more, or 0 for one of
    /// more than 64 bits. That is an error only if there is another one, which
    /// is then not reported: see [`Parser::lexer_error_first`].
    fn read_id(&mut self, start: usize) -> Cow<'a, str> {
        let digits = self.read_while(|byte| byte.is_ascii_digit());
        // `%007` is `%7`.
        let zeros = digits.len() - digits.trim_start_matches('0').len();
        let digits = &digits[zeros.min(digits.len().saturating_sub(1))..];
        if digits.len() < 10 || digits.parse::<u32>().is_ok() {
            return Cow::Borrowed(digits);
        }
        // As in C++, this does not see every number that is too large.
        let value = digits.bytes().try_fold(0u64, |value, byte| {
            let next = value.wrapping_mul(10).wrapping_add(u64::from(byte - b'0'));
            (next >= value).then_some(next)
        });
        let message = match value {
            Some(value) if u32::try_from(value).is_ok() => None,
            Some(_) => Some("invalid value number (too large)"),
            None => Some("constant bigger than 64 bits detected"),
        };
        if let Some(message) = message {
            self.set_number_error(message, start);
        }
        Cow::Owned((value.unwrap_or(0) as u32).to_string())
    }

    fn read_quoted_name(&mut self, start: usize, what: &str) -> Result<Cow<'a, str>> {
        let bytes = self.read_quoted(start, what)?;
        let error = |message| Error::parse_at(message, Span::new(start, self.pos));
        if bytes.contains(&0) {
            return Err(error("NUL character is not allowed in names"));
        }
        let invalid = "name is not valid UTF-8";
        match bytes {
            Cow::Borrowed(bytes) => core::str::from_utf8(bytes)
                .map(Cow::Borrowed)
                .map_err(|_| error(invalid)),
            Cow::Owned(bytes) => String::from_utf8(bytes)
                .map(Cow::Owned)
                .map_err(|_| error(invalid)),
        }
    }

    /// The bytes of a string at the next `"`. `start` is where C++ reports
    /// that the input ends in it, and `what` it says that it is.
    fn read_quoted(&mut self, start: usize, what: &str) -> Result<Cow<'a, [u8]>> {
        debug_assert_eq!(self.bytes[self.pos], b'"');
        let content_start = self.pos + 1;
        let mut escapes = false;
        // `LLLexer::ReadString`: the first `"` ends a string, even after `\`.
        for (offset, &byte) in self.bytes[content_start..].iter().enumerate() {
            match byte {
                b'"' => {
                    self.pos = content_start + offset + 1;
                    let content = &self.bytes[content_start..content_start + offset];
                    return Ok(if escapes {
                        Cow::Owned(unescape_lexed_bytes(content))
                    } else {
                        Cow::Borrowed(content)
                    });
                }
                b'\\' => escapes = true,
                _ => {}
            }
        }
        Err(Error::parse_at(
            format!("end of file in {what}"),
            Span::new(start, self.bytes.len()),
        ))
    }

    /// `LLLexer::LexIdentifier`: a label takes every [`is_ident_char`], but
    /// another word ends where it can: `i32-1` is `i32` and `-1`.
    #[inline(always)]
    fn read_word(&mut self, start: usize) -> Result<Option<Token<'a>>> {
        self.read_bytes_while(is_word_char);
        let is_label = match self.peek_byte() {
            Some(b':') => true,
            Some(b'-' | b'.' | b'$') => self.at_label_tail(),
            _ => false,
        };
        if is_label {
            self.read_bytes_while(is_ident_char);
        } else {
            match self.bytes[start..self.pos] {
                [b'i' | b'b', b'0'..=b'9', ..] => self.read_bit_width(start)?,
                [first @ (b'u' | b's' | b'f'), b'0', b'x', ..] => {
                    if let Some(kind) = self.read_hex_word(start) {
                        let mut token = self.token(kind, start);
                        token.negative = first == b's';
                        return Ok(Some(token));
                    }
                }
                // `cc10` is `cc` and `10`.
                [b'c', b'c', ref rest @ ..] if rest != b"c" => self.pos = start + 2,
                _ => {}
            }
        }
        let word = Cow::Borrowed(&self.source[start..self.pos]);
        Ok(Some(self.token(TokenKind::Ident(word), start)))
    }

    /// The digits of `i32` or `b8`, which end the word.
    #[inline(always)]
    fn read_bit_width(&mut self, start: usize) -> Result<()> {
        if matches!(
            self.bytes[start..self.pos],
            [b'i', b'1' | b'8'] | [b'i', b'3', b'2'] | [b'i', b'6', b'4']
        ) {
            return Ok(());
        }
        let mut bits = 0u32;
        self.pos = start + 1;
        while let Some(byte @ b'0'..=b'9') = self.peek_byte() {
            bits = bits
                .saturating_mul(10)
                .saturating_add(u32::from(byte - b'0'));
            self.pos += 1;
        }
        if valid_bit_width(bits) {
            return Ok(());
        }
        Err(Error::parse_at(
            "bitwidth for integer or byte type out of range",
            Span::new(start, self.pos),
        ))
    }

    /// `isLabelTail`: whether a colon follows the rest of a label.
    fn at_label_tail(&self) -> bool {
        self.bytes[self.pos..]
            .iter()
            .find(|byte| !is_ident_char(**byte))
            == Some(&b':')
    }

    /// The number that `word` is: `[us]0x` and an integer, or `f0x` and the
    /// bits of a floating-point value.
    #[cold]
    fn read_hex_word(&mut self, start: usize) -> Option<TokenKind<'a>> {
        let word = &self.source[start..self.pos];
        let digits = &word[3..];
        if !digits.starts_with(|first: char| first.is_ascii_hexdigit()) {
            return None;
        }
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            self.pos = start + 3;
            return Some(TokenKind::Invalid);
        }
        if word.starts_with('f') {
            return Some(TokenKind::Float(Cow::Borrowed(word)));
        }
        let value = match u128::from_str_radix(digits, 16) {
            Ok(value) if value != 0 => value,
            _ => return Some(TokenKind::WideInt(word)),
        };
        // `s0x7` has three bits, and all are set: it is -1.
        let unused = value.leading_zeros();
        Some(TokenKind::Int(if word.starts_with('s') {
            ((value << unused) as i128 >> unused) as u128
        } else {
            value
        }))
    }

    /// `LLLexer::LexDigitOrNegative`, at a digit or at a `-` before one.
    #[inline(always)]
    fn read_number(&mut self, start: usize) -> Result<Option<Token<'a>>> {
        let negative = self.bytes[start] == b'-';
        let first = start + usize::from(negative);
        let mut pos = first;
        let mut value = 0u64;
        while let Some(byte @ b'0'..=b'9') = self.bytes.get(pos) {
            value = value.wrapping_mul(10).wrapping_add(u64::from(byte - b'0'));
            pos += 1;
        }
        self.pos = pos;
        if self
            .peek_byte()
            .is_some_and(|byte| is_ident_char(byte) || byte == b':')
            && let Some(token) = self.read_number_tail(start)?
        {
            return Ok(Some(token));
        }
        let value = u128::from(value);
        let kind = if pos - first > 19 {
            let text = &self.source[start..pos];
            match text[first - start..].parse::<u128>() {
                Ok(value) if negative => TokenKind::Int(value.wrapping_neg()),
                Ok(value) => TokenKind::Int(value),
                Err(_) => TokenKind::WideInt(text),
            }
        } else if negative {
            TokenKind::Int(value.wrapping_neg())
        } else {
            TokenKind::Int(value)
        };
        let mut token = self.token(kind, start);
        token.negative = negative;
        Ok(Some(token))
    }

    /// What digits before a character of a label start, if no integer.
    #[cold]
    fn read_number_tail(&mut self, start: usize) -> Result<Option<Token<'a>>> {
        let digits = &self.source[start..self.pos];
        if self.peek_byte() == Some(b':') && !digits.starts_with('-') {
            // The number of a label, which names it as `%1` does.
            self.pos = start;
            let number = self.read_id(start).parse().unwrap_or(0);
            return Ok(Some(self.token(TokenKind::Int(number), start)));
        }
        if self.at_label_tail() {
            self.pos = start;
            let label = Cow::Borrowed(self.read_while(is_ident_char));
            return Ok(Some(self.token(TokenKind::Ident(label), start)));
        }
        if self.peek_byte() != Some(b'.') {
            let rest = &self.bytes[start..];
            return if rest.starts_with(b"0x") {
                self.read_hex_float(start).map(Some)
            } else if rest.starts_with(b"-0x") {
                self.read_float_word(start).map(Some)
            } else {
                Ok(None)
            };
        }
        Ok(Some(self.read_fraction(start)))
    }

    /// A decimal floating-point literal, from its `.`.
    fn read_fraction(&mut self, start: usize) -> Token<'a> {
        self.pos += 1;
        self.read_while(|byte| byte.is_ascii_digit());
        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            let sign = matches!(self.peek_byte_at(1), Some(b'+' | b'-'));
            let digits = 1 + usize::from(sign);
            if self
                .peek_byte_at(digits)
                .is_some_and(|byte| byte.is_ascii_digit())
            {
                self.pos += digits;
                self.read_while(|byte| byte.is_ascii_digit());
            }
        }
        self.float_token(start)
    }

    fn float_token(&self, start: usize) -> Token<'a> {
        let text = Cow::Borrowed(&self.source[start..self.pos]);
        self.token(TokenKind::Float(text), start)
    }

    /// The byte at `start`, which no token starts with.
    fn invalid_token(&mut self, start: usize) -> Token<'a> {
        self.pos = start + 1;
        self.token(TokenKind::Invalid, start)
    }

    /// What starts with a `.`, with a `+`, or with a `-` that has no digit
    /// after it: `LLLexer::LexPositive` and the rest of `LexDigitOrNegative`.
    #[cold]
    fn read_signed(&mut self, start: usize) -> Result<Token<'a>> {
        let sign = self.bytes[start];
        if sign != b'+' && self.at_label_tail() {
            let label = Cow::Borrowed(self.read_while(is_ident_char));
            return Ok(self.token(TokenKind::Ident(label), start));
        }
        if sign == b'.' {
            if self.bytes[start..].starts_with(b"...") {
                self.pos += 3;
                return Ok(self.token(TokenKind::Ellipsis, start));
            }
            return Ok(self.invalid_token(start));
        }
        if sign == b'+' && self.peek_byte_at(1).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
            self.read_while(|byte| byte.is_ascii_digit());
            return match self.peek_byte() {
                Some(b'x') => self.read_float_word(start),
                Some(b'.') => Ok(self.read_fraction(start)),
                _ => Ok(self.invalid_token(start)),
            };
        }
        self.read_float_word(start)
    }

    /// `LLLexer::LexFloatStr`: a special value, or a hexadecimal literal with
    /// a `.`, after a sign or none.
    fn read_float_word(&mut self, start: usize) -> Result<Token<'a>> {
        self.pos = start + usize::from(matches!(self.bytes[start], b'+' | b'-'));
        if self.peek_byte() != Some(b'0') {
            let word = self.read_while(is_ident_char);
            if matches!(word, "inf" | "qnan") {
                return Ok(self.float_token(start));
            }
            let mut message = "bad payload format for nan literal";
            if matches!(word, "nan" | "snan") && self.peek_byte() == Some(b'(') {
                self.pos += 1;
                let payload = self.read_while(|byte| byte != b')' && byte != 0);
                if self.peek_byte() == Some(b')') {
                    self.pos += 1;
                    // C++ crashes for other characters after the `0x`.
                    if payload
                        .strip_prefix("0x")
                        .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    {
                        return Ok(self.float_token(start));
                    }
                } else {
                    message = "unclosed nan literal";
                }
            }
            return Err(Error::parse_at(message, Span::new(start, start + 1)));
        }
        self.pos += 1;
        if self.peek_byte() != Some(b'x') {
            return Ok(self.invalid_token(start));
        }
        self.pos += 1;
        if self.read_while(|byte| byte.is_ascii_hexdigit()).is_empty()
            || self.peek_byte() != Some(b'.')
        {
            return Ok(self.invalid_token(start));
        }
        self.pos += 1;
        self.read_while(|byte| byte.is_ascii_hexdigit());
        if !matches!(self.peek_byte(), Some(b'p' | b'P')) {
            return Ok(self.invalid_token(start));
        }
        self.pos += 1;
        if matches!(self.peek_byte(), Some(b'+' | b'-')) {
            self.pos += 1;
        }
        self.read_while(|byte| byte.is_ascii_digit());
        Ok(self.float_token(start))
    }

    /// `LLLexer::Lex0x`: the bits of a floating-point value after a `0x`, and
    /// after a letter for the types other than double.
    fn read_hex_float(&mut self, start: usize) -> Result<Token<'a>> {
        self.pos = start + 2;
        let letter = self
            .peek_byte()
            .filter(|byte| matches!(byte, b'K' | b'L' | b'M' | b'H' | b'R'));
        self.pos += usize::from(letter.is_some());
        let digits = self.read_while(|byte| byte.is_ascii_hexdigit());
        if digits.is_empty() {
            return Ok(self.invalid_token(start));
        }
        if self.peek_byte() == Some(b'.') {
            return self.read_float_word(start);
        }
        let limit = match letter {
            Some(b'K') => 20,
            Some(b'L' | b'M') => 32,
            _ => 16,
        };
        let mut text = Cow::Borrowed(&self.source[start..self.pos]);
        if limit == 16 {
            // As in C++, this does not see every number that is too large.
            let value = digits.bytes().try_fold(0u64, |value, byte| {
                let next = value
                    .wrapping_mul(16)
                    .wrapping_add(u64::from(hex_digit(byte)?));
                (next >= value).then_some(next)
            });
            if value.is_none() {
                self.set_number_error("constant bigger than 64 bits detected", start);
            }
            let value = value.unwrap_or(0);
            if let Some(letter) = letter
                && value > 0xffff
            {
                let name = if letter == b'H' { "half" } else { "bfloat" };
                return Err(Error::parse_at(
                    format!("hexadecimal constant too large for {name} (16-bit)"),
                    Span::new(start, self.pos),
                ));
            }
            if digits.len() > limit {
                let letter = letter.map_or("", |_| &text[2..3]);
                text = Cow::Owned(format!("0x{letter}{value:X}"));
            }
        } else if digits.len() > limit {
            self.set_number_error("constant bigger than 128 bits detected", start);
            text = Cow::Borrowed(&self.source[start..start + 3 + limit]);
        }
        Ok(self.token(TokenKind::Float(text), start))
    }

    fn set_number_error(&mut self, message: &str, start: usize) {
        self.number_error = Some(Error::parse_at(message, Span::new(start, self.pos)));
    }
}

fn is_ident_char(byte: u8) -> bool {
    IDENT_CHAR[byte as usize]
}

/// Whether a word that is no label may have `byte` in it.
fn is_word_char(byte: u8) -> bool {
    WORD_CHAR[byte as usize]
}

const fn build_ident_table(label: bool) -> [bool; 256] {
    let mut table = [false; 256];
    let mut byte = 0usize;
    while byte < 256 {
        let ch = byte as u8;
        table[byte] = (ch >= b'a' && ch <= b'z')
            || (ch >= b'A' && ch <= b'Z')
            || (ch >= b'0' && ch <= b'9')
            || ch == b'_'
            || (label && matches!(ch, b'.' | b'$' | b'-'));
        byte += 1;
    }
    table
}

const IDENT_CHAR: [bool; 256] = build_ident_table(true);
const WORD_CHAR: [bool; 256] = build_ident_table(false);

fn is_metadata_name_char(byte: u8) -> bool {
    byte == b'\\' || IDENT_CHAR[byte as usize]
}

fn parse_hex_float_parts(rest: &str) -> Option<(u128, i32, bool)> {
    let (mantissa, exponent) = match rest.split_once(['p', 'P']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (rest, 0),
    };
    let (integer, fraction) = match mantissa.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (mantissa, ""),
    };
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut digits = Vec::with_capacity(integer.len() + fraction.len());
    digits.extend_from_slice(integer.as_bytes());
    digits.extend_from_slice(fraction.as_bytes());
    let mut sig = 0u128;
    let mut remaining = 0usize;
    let mut sticky = false;
    for (index, &byte) in digits.iter().enumerate() {
        let digit = u128::from(hex_digit(byte)?);
        match sig
            .checked_mul(16)
            .and_then(|value| value.checked_add(digit))
        {
            Some(value) => sig = value,
            None => {
                remaining = digits.len() - index;
                sticky = digits[index..]
                    .iter()
                    .any(|&byte| hex_digit(byte).is_some_and(|digit| digit != 0));
                break;
            }
        }
    }
    let frac_len = i32::try_from(fraction.len()).ok()?;
    let remaining = i32::try_from(remaining).ok()?;
    let exp2 = exponent
        .saturating_sub(frac_len.saturating_mul(4))
        .saturating_add(remaining.saturating_mul(4));
    Some((sig, exp2, sticky))
}

struct BinaryLayout {
    exp_bits: u32,
    frac_bits: u32,
    integer: bool,
    bias: i32,
}

fn binary_layout(kind: FloatKind) -> Option<BinaryLayout> {
    Some(match kind {
        FloatKind::Half => BinaryLayout {
            exp_bits: 5,
            frac_bits: 10,
            integer: false,
            bias: 15,
        },
        FloatKind::BFloat => BinaryLayout {
            exp_bits: 8,
            frac_bits: 7,
            integer: false,
            bias: 127,
        },
        FloatKind::Float => BinaryLayout {
            exp_bits: 8,
            frac_bits: 23,
            integer: false,
            bias: 127,
        },
        FloatKind::Double => BinaryLayout {
            exp_bits: 11,
            frac_bits: 52,
            integer: false,
            bias: 1023,
        },
        FloatKind::X86Fp80 => BinaryLayout {
            exp_bits: 15,
            frac_bits: 63,
            integer: true,
            bias: 16383,
        },
        FloatKind::Fp128 => BinaryLayout {
            exp_bits: 15,
            frac_bits: 112,
            integer: false,
            bias: 16383,
        },
        FloatKind::PpcFp128 => return None,
    })
}

fn round_shift_sticky(sig: u128, shift: u32, sticky: bool) -> u128 {
    if shift == 0 {
        return sig;
    }
    if shift >= 128 {
        if shift > 128 {
            return 0;
        }
        let halfway = 1u128 << 127;
        return u128::from(sig > halfway || (sig == halfway && sticky));
    }
    let truncated = sig >> shift;
    let remainder = sig & ((1u128 << shift) - 1);
    let halfway = 1u128 << (shift - 1);
    if remainder > halfway || (remainder == halfway && (sticky || truncated & 1 == 1)) {
        truncated + 1
    } else {
        truncated
    }
}

fn double_significand_units(bits: u64, exp2: i32) -> u128 {
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = u128::from(bits & ((1u64 << 52) - 1));
    if exponent == 0 {
        if fraction == 0 {
            return 0;
        }
        let shift = -1074 - exp2;
        return if shift >= 0 {
            fraction << shift
        } else {
            fraction >> -shift
        };
    }
    if exponent == 0x7ff {
        return u128::MAX;
    }
    let significand = (1u128 << 52) | fraction;
    let high_exp2 = exponent - 1023 - 52;
    let shift = high_exp2 - exp2;
    if shift >= 0 {
        significand << shift
    } else {
        significand >> -shift
    }
}

fn encode_binary(sign: bool, sig: u128, exp2: i32, sticky: bool, kind: FloatKind) -> u128 {
    if kind == FloatKind::PpcFp128 {
        if sig == 0 {
            let high = encode_binary(sign, 0, 0, false, FloatKind::Double) as u64;
            return u128::from(high) << 64;
        }
        let Some(layout) = binary_layout(FloatKind::Double) else {
            return 0;
        };
        let msb = 127 - sig.leading_zeros();
        let mut exponent = exp2.saturating_add(msb as i32);
        if exponent > layout.bias {
            let high = encode_binary(sign, 1, 1 << 20, false, FloatKind::Double) as u64;
            return u128::from(high) << 64;
        }
        let precision = 106u32;
        let shift = msb as i32 + 1 - precision as i32;
        let mut significand = if shift > 0 {
            round_shift_sticky(sig, shift as u32, sticky)
        } else {
            sig << (-shift) as u32
        };
        if significand >> precision != 0 {
            significand >>= 1;
            exponent += 1;
        }
        // Encode the high word from the full significand so subnormal
        // rounding happens once. Splitting first and re-rounding the high
        // word loses the carry for values below the smallest normal double.
        let scale = exponent - 105;
        let high = encode_binary(sign, significand, scale, false, FloatKind::Double) as u64;
        if (high >> 52) & 0x7ff == 0x7ff {
            return u128::from(high) << 64;
        }
        let high_units = double_significand_units(high, scale);
        let residual = significand as i128 - high_units as i128;
        if residual == 0 {
            return u128::from(high) << 64;
        }
        let low = encode_binary(
            (residual < 0) != sign,
            residual.unsigned_abs(),
            exponent - 105,
            false,
            FloatKind::Double,
        ) as u64;
        if low & ((1u64 << 63) - 1) == 0 {
            return u128::from(high) << 64;
        }
        return (u128::from(high) << 64) | u128::from(low);
    }
    let layout = match binary_layout(kind) {
        Some(layout) => layout,
        None => return 0,
    };
    let sign_shift = layout.exp_bits + layout.frac_bits + u32::from(layout.integer);
    let sign_bit = if sign { 1u128 << sign_shift } else { 0 };
    let exp_shift = layout.frac_bits + u32::from(layout.integer);
    let exp_all = (1u128 << layout.exp_bits) - 1;
    let integer_bit = if layout.integer {
        1u128 << layout.frac_bits
    } else {
        0
    };
    let inf = sign_bit | (exp_all << exp_shift) | integer_bit;
    if sig == 0 {
        return sign_bit;
    }
    let msb = 127 - sig.leading_zeros();
    let mut exponent = exp2.saturating_add(msb as i32);
    if exponent > layout.bias {
        return inf;
    }
    let pbits = layout.frac_bits + 1;
    let min_exp = 1 - layout.bias;
    if exponent >= min_exp {
        let shift = msb as i32 + 1 - pbits as i32;
        let mut rounded = if shift > 0 {
            round_shift_sticky(sig, shift as u32, sticky)
        } else {
            sig << (-shift) as u32
        };
        if rounded >> pbits != 0 {
            rounded >>= 1;
            exponent += 1;
            if exponent > layout.bias {
                return inf;
            }
        }
        let exp_field = (exponent + layout.bias) as u128;
        if layout.integer {
            return sign_bit | (exp_field << exp_shift) | rounded;
        }
        let frac_mask = (1u128 << layout.frac_bits) - 1;
        return sign_bit | (exp_field << exp_shift) | (rounded & frac_mask);
    }
    let fixed_shift = exp2
        .saturating_add(pbits as i32)
        .saturating_sub(1)
        .saturating_sub(min_exp);
    let rounded = if fixed_shift > 0 {
        sig << fixed_shift as u32
    } else {
        round_shift_sticky(sig, fixed_shift.unsigned_abs(), sticky)
    };
    if layout.integer {
        if rounded & (1u128 << layout.frac_bits) != 0 {
            return sign_bit | (1u128 << exp_shift) | rounded;
        }
        return sign_bit | rounded;
    }
    if rounded & (1u128 << layout.frac_bits) != 0 {
        return sign_bit | (1u128 << layout.frac_bits);
    }
    sign_bit | rounded
}

fn encode_f64(value: f64, kind: FloatKind) -> u128 {
    let bits = value.to_bits();
    let sign = bits >> 63 != 0;
    let exp = ((bits >> 52) & 0x7ff) as u32;
    let frac = bits & 0x000f_ffff_ffff_ffff;
    if exp == 0x7ff {
        if frac == 0 {
            // Any exponent beyond the format's maximum selects the infinity path.
            return encode_binary(sign, 1, 1 << 20, false, kind);
        }
        return encode_f64_nan(sign, bits, kind);
    }
    if exp == 0 {
        return encode_binary(sign, u128::from(frac), -1074, false, kind);
    }
    encode_binary(
        sign,
        u128::from((1u64 << 52) | frac),
        exp as i32 - 1023 - 52,
        false,
        kind,
    )
}

fn encode_f64_nan(sign: bool, bits: u64, kind: FloatKind) -> u128 {
    match kind {
        FloatKind::Half => u128::from(f64_to_half_bits(bits)),
        FloatKind::BFloat => u128::from(f64_to_bfloat_bits(bits)),
        FloatKind::Float => u128::from(f64_to_f32_bits(bits)),
        FloatKind::Double => u128::from(bits),
        FloatKind::Fp128 => {
            let frac = u128::from(bits & 0x000f_ffff_ffff_ffff);
            let sign = if sign { 1u128 << 127 } else { 0 };
            sign | (0x7fffu128 << 112) | (frac << 60)
        }
        FloatKind::X86Fp80 => {
            let frac = u128::from(bits & 0x000f_ffff_ffff_ffff);
            let sign = if sign { 1u128 << 79 } else { 0 };
            sign | (0x7fffu128 << 64) | (1u128 << 63) | (frac << 11)
        }
        FloatKind::PpcFp128 => u128::from(bits) << 64,
    }
}

/// The largest power of five in a limb.
pub(crate) const FIVE_POW_13: u32 = 5u32.pow(13);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub(crate) fn from_u128(mut value: u128) -> Self {
        let mut limbs = Vec::new();
        while value != 0 {
            limbs.push(value as u32);
            value >>= 32;
        }
        Self { limbs }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub(crate) fn bit_len(&self) -> usize {
        match self.limbs.last() {
            Some(&last) => (self.limbs.len() - 1) * 32 + (32 - last.leading_zeros() as usize),
            None => 0,
        }
    }

    fn bit(&self, index: usize) -> bool {
        let limb = index / 32;
        let offset = index % 32;
        self.limbs
            .get(limb)
            .is_some_and(|&value| value & (1u32 << offset) != 0)
    }

    fn any_bits_below(&self, limit: usize) -> bool {
        let full = limit / 32;
        if self.limbs.iter().take(full).any(|&limb| limb != 0) {
            return true;
        }
        let rem = limit % 32;
        rem != 0
            && self
                .limbs
                .get(full)
                .is_some_and(|&limb| limb & ((1u32 << rem) - 1) != 0)
    }

    pub(crate) fn mul_small(&mut self, factor: u32) {
        self.mul_small_add(factor, 0);
    }

    /// Multiplies by 5^`exponent`.
    pub(crate) fn mul_pow5(&mut self, exponent: usize) {
        for _ in 0..exponent / 13 {
            self.mul_small(FIVE_POW_13);
        }
        self.mul_small(5u32.pow((exponent % 13) as u32));
    }

    /// Divides by `divisor`, rounding down, and returns the remainder.
    /// `divisor` must not be zero.
    pub(crate) fn div_small(&mut self, divisor: u32) -> u32 {
        let divisor = u64::from(divisor);
        let mut remainder = 0u64;
        for limb in self.limbs.iter_mut().rev() {
            let value = (remainder << 32) | u64::from(*limb);
            *limb = (value / divisor) as u32;
            remainder = value % divisor;
        }
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        remainder as u32
    }

    fn mul_small_add(&mut self, factor: u32, add: u32) {
        let mut carry = u64::from(add);
        for limb in &mut self.limbs {
            let value = u64::from(*limb) * u64::from(factor) + carry;
            *limb = value as u32;
            carry = value >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn shl(&self, bits: usize) -> Self {
        let mut out = self.clone();
        out.shl_assign(bits);
        out
    }

    pub(crate) fn shl_assign(&mut self, bits: usize) {
        if self.is_zero() {
            return;
        }
        let words = bits / 32;
        let rem = (bits % 32) as u32;
        if words != 0 {
            let mut limbs = vec![0; words];
            limbs.extend_from_slice(&self.limbs);
            self.limbs = limbs;
        }
        if rem != 0 {
            let mut carry = 0u32;
            for limb in &mut self.limbs[words..] {
                let value = (u64::from(*limb) << rem) | u64::from(carry);
                *limb = value as u32;
                carry = (value >> 32) as u32;
            }
            if carry != 0 {
                self.limbs.push(carry);
            }
        }
    }

    /// Shifts right, dropping the bits shifted out.
    pub(crate) fn shr_assign(&mut self, bits: usize) {
        let words = bits / 32;
        if words >= self.limbs.len() {
            self.limbs.clear();
            return;
        }
        self.limbs.drain(..words);
        let rem = (bits % 32) as u32;
        if rem != 0 {
            let mut carry = 0u32;
            for limb in self.limbs.iter_mut().rev() {
                let value = *limb;
                *limb = (value >> rem) | (carry << (32 - rem));
                carry = value & ((1u32 << rem) - 1);
            }
        }
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn cmp(&self, other: &Self) -> Ordering {
        self.limbs
            .len()
            .cmp(&other.limbs.len())
            .then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0i64;
        for index in 0..self.limbs.len() {
            let rhs = i64::from(other.limbs.get(index).copied().unwrap_or(0));
            let value = i64::from(self.limbs[index]) - rhs - borrow;
            if value < 0 {
                self.limbs[index] = (value + (1i64 << 32)) as u32;
                borrow = 1;
            } else {
                self.limbs[index] = value as u32;
                borrow = 0;
            }
        }
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub(crate) fn to_u128(&self) -> u128 {
        let mut value = 0u128;
        for (index, limb) in self.limbs.iter().take(4).enumerate() {
            value |= u128::from(*limb) << (index * 32);
        }
        value
    }

    fn shr_u128(&self, shift: usize) -> u128 {
        let mut value = 0u128;
        for index in 0..128 {
            if self.bit(shift + index) {
                value |= 1u128 << index;
            }
        }
        value
    }
}

fn div_rem(num: &BigUint, den: &BigUint) -> (u128, BigUint) {
    let mut remainder = num.clone();
    let mut shift = remainder.bit_len().saturating_sub(den.bit_len());
    while shift != 0 && remainder.cmp(&den.shl(shift)) == Ordering::Less {
        shift -= 1;
    }
    debug_assert!(shift < 128);
    let mut quotient = 0u128;
    for index in (0..=shift).rev() {
        let divisor = den.shl(index);
        if remainder.cmp(&divisor) != Ordering::Less {
            remainder.sub_assign(&divisor);
            quotient |= 1u128 << index;
        }
    }
    (quotient, remainder)
}

fn round_shifted(quotient: u128, guard: bool, lower: bool) -> u128 {
    if guard && (lower || quotient & 1 == 1) {
        quotient + 1
    } else {
        quotient
    }
}

fn round_divided(quotient: u128, remainder: &BigUint, denominator: &BigUint) -> u128 {
    match remainder.shl(1).cmp(denominator) {
        Ordering::Greater => quotient + 1,
        Ordering::Equal if quotient & 1 == 1 => quotient + 1,
        _ => quotient,
    }
}

fn parse_decimal_exponent(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0i64;
    for byte in digits.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    Some(if negative { -value } else { value })
}

/// How many significant decimal digits a value needs to compare as itself
/// with every float of `kind` and every midpoint of two of them.
///
/// Such a number is `m * 2^e` with `m < 2^(precision + 1)`. The most digits
/// are those of `m * 5^-e` for the lowest `e`, that of a midpoint of two
/// subnormals: 768 for binary64 and 11564 for binary128.
fn significant_digits(kind: FloatKind) -> Option<usize> {
    let (precision, _, min_exp) = decimal_layout(kind)?;
    let precision = usize::try_from(precision).ok()?;
    let twos = precision + usize::try_from(-min_exp).ok()?;
    // log10(2) < 0.302 and log10(5) < 0.699.
    Some(((precision + 1) * 302 + twos * 699) / 1000 + 2)
}

/// The significand and the decimal exponent of a decimal literal, for a
/// float that `max_digits` digits tell from every other
/// ([`significant_digits`]).
fn parse_decimal_parts(text: &str, max_digits: usize) -> Option<(BigUint, i64)> {
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, parse_decimal_exponent(exponent)?),
        None => (text, 0),
    };
    let (integer, fraction) = match mantissa.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (mantissa, ""),
    };
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut nonzero: Option<(usize, usize)> = None;
    for (index, byte) in integer.bytes().chain(fraction.bytes()).enumerate() {
        if !byte.is_ascii_digit() {
            return None;
        }
        if byte != b'0' {
            nonzero = Some((nonzero.map_or(index, |(first, _)| first), index + 1));
        }
    }
    let Some((first, last)) = nonzero else {
        return Some((BigUint::zero(), 0));
    };
    // Multiplying the significand by ten costs its length, so a long literal
    // would cost its length squared. Digits past the ones that matter count
    // only as "more than what is read".
    let kept = (last - first).min(max_digits);
    let digits = integer
        .bytes()
        .chain(fraction.bytes())
        .skip(first)
        .take(kept)
        .map(|byte| u32::from(byte - b'0'));
    let mut end = first + kept;
    let dropped = (end < last).then_some(1);
    end += usize::from(end < last);
    let mut significand = BigUint::zero();
    let mut group = 0;
    let mut group_size = 1;
    for digit in digits.chain(dropped) {
        group = group * 10 + digit;
        group_size *= 10;
        if group_size == 1_000_000_000 {
            significand.mul_small_add(group_size, group);
            group = 0;
            group_size = 1;
        }
    }
    significand.mul_small_add(group_size, group);
    let exp10 = exponent.saturating_add(integer.len() as i64 - end as i64);
    Some((significand, exp10))
}

fn decimal_layout(kind: FloatKind) -> Option<(u32, i32, i32)> {
    let layout = binary_layout(if kind == FloatKind::PpcFp128 {
        FloatKind::Double
    } else {
        kind
    })?;
    let precision = if kind == FloatKind::PpcFp128 {
        106
    } else {
        layout.frac_bits + 1
    };
    // Legacy PowerPC double-double has 106 bits with minExponent -969, making
    // its smallest quantum 2^-1074, the same as binary64.
    let min_exp = if kind == FloatKind::PpcFp128 {
        -969
    } else {
        1 - layout.bias
    };
    Some((precision, layout.bias, min_exp))
}

fn parse_decimal_bits(
    negative: bool,
    significand: BigUint,
    exp10: i64,
    kind: FloatKind,
) -> Option<u128> {
    if significand.is_zero() {
        return Some(encode_binary(negative, 0, 0, false, kind));
    }
    let (precision, bias, min_exp) = decimal_layout(kind)?;
    // Values far out of range round to infinity or zero, which the exact
    // path below rejects too; these bounds only spare it huge numbers. The
    // significand's log2 lies in [bits - 1, bits), so each bound errs on the
    // side of the exact path, and none depends on a libm rounding.
    let bits = significand.bit_len() as f64;
    let scale = exp10 as f64 * std::f64::consts::LOG2_10;
    if bits - 1.0 + scale > f64::from(bias) + 4.0 {
        return None;
    }
    let min_subnormal = i64::from(min_exp) - i64::from(precision) + 1;
    if bits + scale < min_subnormal as f64 - 4.0 {
        return None;
    }
    let (quotient, mut exponent, residual) = if exp10 >= 0 {
        let mut integer = significand;
        integer.mul_pow5(usize::try_from(exp10).ok()?);
        let bits = integer.bit_len();
        let exponent = exp10 + bits as i64 - 1;
        if bits > precision as usize {
            let shift = bits - precision as usize;
            let quotient = integer.shr_u128(shift);
            let guard = integer.bit(shift - 1);
            let lower = integer.any_bits_below(shift - 1);
            let rounded = round_shifted(quotient, guard, lower);
            let rounded_up = rounded != quotient;
            (rounded, exponent, if rounded_up { false } else { lower })
        } else {
            (
                integer.to_u128() << (precision as usize - bits),
                exponent,
                false,
            )
        }
    } else {
        let exponent10 = usize::try_from(exp10.unsigned_abs()).ok()?;
        let exponent10_i64 = i64::try_from(exponent10).ok()?;
        let mut denominator = BigUint::from_u128(1);
        denominator.mul_pow5(exponent10);
        let numerator = significand;
        let mut fraction_exponent = numerator.bit_len() as i64 - denominator.bit_len() as i64;
        let ordered = if fraction_exponent >= 0 {
            numerator.cmp(&denominator.shl(fraction_exponent as usize))
        } else {
            numerator
                .shl(fraction_exponent.unsigned_abs() as usize)
                .cmp(&denominator)
        };
        if ordered == Ordering::Less {
            fraction_exponent -= 1;
        }
        let exponent = fraction_exponent - exponent10_i64;
        // Subnormals have a fixed quantum, so round once at that scale instead
        // of rounding to normal precision and letting encode_binary round again.
        let subnormal = exponent < i64::from(min_exp);
        let scale = if subnormal {
            -i64::from(min_exp) + i64::from(precision) - 1 - exponent10_i64
        } else {
            i64::from(precision) - 1 - fraction_exponent
        };
        let (scaled_numerator, scaled_denominator) = if scale >= 0 {
            (numerator.shl(scale as usize), denominator)
        } else {
            (numerator, denominator.shl(scale.unsigned_abs() as usize))
        };
        let (quotient, remainder) = div_rem(&scaled_numerator, &scaled_denominator);
        let rounded = round_divided(quotient, &remainder, &scaled_denominator);
        let rounded_up = rounded != quotient;
        (
            rounded,
            if subnormal {
                i64::from(min_exp)
            } else {
                exponent
            },
            if rounded_up {
                false
            } else {
                !remainder.is_zero()
            },
        )
    };
    let quotient = if quotient >> precision != 0 {
        exponent += 1;
        quotient >> 1
    } else {
        quotient
    };
    let exp2 = i32::try_from(exponent - i64::from(precision) + 1).ok()?;
    let bits = encode_binary(negative, quotient, exp2, residual, kind);
    if decimal_rounds_to_zero_or_inf(bits, kind) {
        return None;
    }
    Some(bits)
}

fn decimal_rounds_to_zero_or_inf(bits: u128, kind: FloatKind) -> bool {
    let zero = if kind == FloatKind::PpcFp128 {
        bits & ((1u128 << 127) - 1) == 0
    } else {
        binary_layout(kind).is_some_and(|layout| {
            let sign_shift = layout.exp_bits + layout.frac_bits + u32::from(layout.integer);
            bits & ((1u128 << sign_shift) - 1) == 0
        })
    };
    zero || matches!(
        crate::float::format_special(bits, kind),
        Some(text) if text.ends_with("inf")
    )
}

fn valid_bit_width(bits: u32) -> bool {
    (1..=(1 << 23)).contains(&bits)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The bits of a floating-point literal, in the words of LLParser if `kind`
/// cannot hold it.
pub(crate) fn parse_float_bits(text: &str, kind: FloatKind) -> Option<u128> {
    parse_float_literal(text, kind).ok()
}

/// Whether a literal is `lltok::APFloat`: the bits of a double.
fn is_double_bits(text: &str) -> bool {
    text.strip_prefix("0x")
        .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn parse_float_literal(text: &str, kind: FloatKind) -> core::result::Result<u128, &'static str> {
    if is_double_bits(text) {
        let bits = u64::from_str_radix(&text[2..], 16).unwrap_or(0);
        return convert_double_bits(bits, kind);
    }
    if let Some((width, bits)) = parse_float_pattern(text) {
        let expected = match kind {
            FloatKind::Half | FloatKind::BFloat => 16,
            FloatKind::Float => 32,
            FloatKind::Double => 64,
            FloatKind::X86Fp80 => 80,
            FloatKind::Fp128 | FloatKind::PpcFp128 => 128,
        };
        if width != expected {
            return Err("float hex literal has incorrect number of bits");
        }
        // This module has the first of the two doubles in the high bits.
        return Ok(match kind {
            FloatKind::PpcFp128 => bits.rotate_left(64),
            _ => bits,
        });
    }
    if let Some(bits) = crate::float::parse_special(text, kind) {
        return Ok(bits);
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    const OVERFLOW: &str = "floating-point constant overflowed type";
    const UNDERFLOW: &str = "floating-point constant underflowed type";
    let invalid = "invalid floating-point literal";
    let (bits, is_zero) = if let Some(digits) = digits.strip_prefix("0x") {
        let (sig, exp2, sticky) = parse_hex_float_parts(digits).ok_or(invalid)?;
        let bits = encode_binary(negative, sig, exp2, sticky, kind);
        (bits, sig == 0 && !sticky)
    } else {
        let max_digits = significant_digits(kind).ok_or(invalid)?;
        let (significand, exp10) = parse_decimal_parts(digits, max_digits).ok_or(invalid)?;
        let is_zero = digits
            .bytes()
            .take_while(|byte| !matches!(byte, b'e' | b'E'))
            .all(|byte| matches!(byte, b'0' | b'.'));
        // Out of range in one direction or the other.
        let log2 = significand.bit_len() as f64 + exp10 as f64 * std::f64::consts::LOG2_10;
        let out_of_range = if log2 > 0.0 { OVERFLOW } else { UNDERFLOW };
        let bits = parse_decimal_bits(negative, significand, exp10, kind).ok_or(out_of_range)?;
        (bits, is_zero)
    };
    let infinity = crate::float::parse_special("+inf", kind).ok_or(invalid)?;
    let sign = match kind {
        FloatKind::Half | FloatKind::BFloat => 1 << 15,
        FloatKind::Float => 1 << 31,
        FloatKind::Double => 1 << 63,
        FloatKind::X86Fp80 => 1 << 79,
        FloatKind::Fp128 | FloatKind::PpcFp128 => 1u128 << 127,
    };
    match bits & !sign {
        0 if !is_zero => Err(UNDERFLOW),
        value if value == infinity => Err(OVERFLOW),
        _ => Ok(bits),
    }
}

/// `lltok::FloatHexLiteral`: the bits after `f0x`, or after `0x` and a letter,
/// and how many they are.
fn parse_float_pattern(text: &str) -> Option<(usize, u128)> {
    if let Some(digits) = text.strip_prefix("f0x") {
        return Some(match u128::from_str_radix(digits, 16) {
            Ok(bits) => (digits.len() * 4, bits),
            // No type is that wide.
            Err(_) => (usize::MAX, 0),
        });
    }
    let rest = text.strip_prefix("0x")?;
    let digits = rest.get(1..)?;
    let value = |digits: &str| u128::from_str_radix(digits, 16).unwrap_or(0);
    match rest.as_bytes()[0] {
        b'H' | b'R' => Some((16, value(digits))),
        // The first four digits are the high bits, even of a shorter number.
        b'K' => {
            let (high, low) = digits.split_at(digits.len().min(4));
            Some((80, value(high) << 64 | value(low)))
        }
        // The first sixteen are the low bits, if there are as many.
        b'L' | b'M' => {
            let (low, high) = digits.split_at(if digits.len() < 16 { 0 } else { 16 });
            Some((128, value(high) << 64 | value(low)))
        }
        _ => None,
    }
}

/// `ConstantFP::isValueValidForType` for a double: the type must hold it
/// without loss, and only LLLexer's own literals are of the wide types.
fn convert_double_bits(bits: u64, kind: FloatKind) -> core::result::Result<u128, &'static str> {
    let wide = match kind {
        FloatKind::Double => return Ok(u128::from(bits)),
        FloatKind::Half | FloatKind::BFloat | FloatKind::Float => None,
        FloatKind::X86Fp80 => Some("floating point constant does not have type 'x86_fp80'"),
        FloatKind::Fp128 => Some("floating point constant does not have type 'fp128'"),
        FloatKind::PpcFp128 => Some("floating point constant does not have type 'ppc_fp128'"),
    };
    if let Some(message) = wide {
        return Err(message);
    }
    let converted = encode_f64(f64::from_bits(bits), kind);
    let (back, fraction_bits) = match kind {
        FloatKind::Half => (crate::float::half_to_f64(converted as u16), 10),
        FloatKind::BFloat => (crate::float::bfloat_to_f64(converted as u16), 7),
        _ => (f64::from(f32::from_bits(converted as u32)), 23),
    };
    let is_exact = if f64::from_bits(bits).is_nan() {
        // The bits of a NaN that do not fit are dropped.
        bits << (12 + fraction_bits) == 0
    } else {
        back.to_bits() == bits
    };
    if is_exact {
        Ok(converted)
    } else {
        Err("floating point constant invalid for type")
    }
}

fn round_shift(value: u64, shift: u32) -> u64 {
    if shift == 0 {
        return value;
    }
    if shift >= 64 {
        return 0;
    }
    let truncated = value >> shift;
    let mask = (1u64 << shift) - 1;
    let remainder = value & mask;
    let halfway = 1u64 << (shift - 1);
    if remainder > halfway || (remainder == halfway && truncated & 1 == 1) {
        truncated + 1
    } else {
        truncated
    }
}

fn f64_to_f32_bits(bits: u64) -> u32 {
    let sign = ((bits >> 63) as u32) << 31;
    let exp = ((bits >> 52) & 0x7ff) as u32;
    let frac = bits & 0x000f_ffff_ffff_ffff;
    if exp == 0x7ff {
        if frac == 0 {
            return sign | 0x7f80_0000;
        }
        let payload = ((frac >> 29) as u32) & 0x007f_ffff;
        return sign | 0x7f80_0000 | payload.max(1);
    }
    (f64::from_bits(bits) as f32).to_bits()
}

fn f64_to_bfloat_bits(bits: u64) -> u16 {
    let sign = ((bits >> 48) & 0x8000) as u16;
    let exp = ((bits >> 52) & 0x7ff) as u32;
    let frac = bits & 0x000f_ffff_ffff_ffff;
    if exp == 0x7ff {
        if frac == 0 {
            return sign | 0x7f80;
        }
        let payload = ((frac >> 45) as u16) & 0x007f;
        return sign | 0x7f80 | payload.max(1);
    }
    if exp == 0 {
        return sign;
    }
    let unbiased = exp as i32 - 1023;
    if unbiased > 127 {
        return sign | 0x7f80;
    }
    let significand = 0x0010_0000_0000_0000u64 | frac;
    if unbiased >= -126 {
        let mut rounded = round_shift(significand, 45) as u32;
        let mut exponent = unbiased + 127;
        if rounded >= 0x100 {
            rounded = 0;
            exponent += 1;
        }
        if exponent >= 0xff {
            return sign | 0x7f80;
        }
        return sign | ((exponent as u16) << 7) | (rounded as u16 & 0x007f);
    }
    if unbiased < -134 {
        return sign;
    }
    let shift = (-unbiased - 81) as u32;
    let rounded = round_shift(significand, shift);
    if rounded >= 0x80 {
        sign | 0x0080
    } else {
        sign | rounded as u16
    }
}

fn f64_to_half_bits(bits: u64) -> u16 {
    let sign = ((bits >> 48) & 0x8000) as u16;
    let exp = ((bits >> 52) & 0x7ff) as u32;
    let frac = bits & 0x000f_ffff_ffff_ffff;
    if exp == 0x7ff {
        if frac == 0 {
            return sign | 0x7c00;
        }
        let payload = ((frac >> 42) as u16) & 0x03ff;
        return sign | 0x7c00 | payload.max(1);
    }
    if exp == 0 {
        return sign;
    }
    let unbiased = exp as i32 - 1023;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    let significand = 0x0010_0000_0000_0000u64 | frac;
    if unbiased >= -14 {
        let mut rounded = round_shift(significand, 42) as u32;
        let mut exponent = unbiased + 15;
        if rounded >= 0x800 {
            rounded = 0;
            exponent += 1;
        }
        if exponent >= 0x1f {
            return sign | 0x7c00;
        }
        return sign | ((exponent as u16) << 10) | (rounded as u16 & 0x03ff);
    }
    if unbiased < -25 {
        return sign;
    }
    let shift = (28 - unbiased) as u32;
    let rounded = round_shift(significand, shift);
    if rounded >= 0x400 {
        sign | 0x0400
    } else {
        sign | rounded as u16
    }
}

const MAX_ALIGNMENT: u64 = 1 << 32;

fn is_unnamed_symbol(name: &str, quoted: bool) -> bool {
    name.is_empty()
        || (!quoted && !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_type_attribute(name: &str) -> bool {
    matches!(
        name,
        "byval" | "sret" | "inalloca" | "preallocated" | "byref" | "elementtype"
    )
}

pub(crate) fn normalize_group_attribute(attr: Attribute) -> Attribute {
    let text = attr.0;
    if let Some(value) = text
        .strip_prefix("alignstack(")
        .and_then(|value| value.strip_suffix(')'))
    {
        return Attribute(format!("alignstack={value}"));
    }
    if let Some(value) = text.strip_prefix("align ") {
        return Attribute(format!("align={value}"));
    }
    if let Some(value) = text
        .strip_prefix("align(")
        .and_then(|value| value.strip_suffix(')'))
    {
        return Attribute(format!("align={value}"));
    }
    Attribute(text)
}

pub(crate) fn split_attribute_body(text: &str) -> Vec<&str> {
    let mut attrs = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if ch.is_whitespace() && depth == 0 => {
                let attr = text[start..offset].trim();
                if !attr.is_empty() {
                    attrs.push(attr);
                }
                start = offset + ch.len_utf8();
            }
            _ => {}
        }
    }
    let attr = text[start..].trim();
    if !attr.is_empty() {
        attrs.push(attr);
    }
    attrs
}

fn attribute_key(text: &str) -> &str {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('"') {
        let mut escaped = false;
        for (offset, ch) in rest.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return &text[..offset + 2];
            }
        }
        return text;
    }
    let end = text
        .find(|ch: char| ch == '(' || ch == '=' || ch.is_whitespace())
        .unwrap_or(text.len());
    &text[..end]
}

fn legacy_memory_mask(text: &str) -> Option<u8> {
    Some(match text {
        "readnone" => 0,
        "readonly" => 0x15,
        "writeonly" => 0x2a,
        "argmemonly" => 0x03,
        "inaccessiblememonly" => 0x0c,
        "inaccessiblemem_or_argmemonly" => 0x0f,
        _ => return None,
    })
}

fn is_memory_attribute(text: &str) -> bool {
    legacy_memory_mask(text.trim()).is_some() || text.trim_start().starts_with("memory(")
}

fn memory_modref_name(value: u8) -> &'static str {
    match value {
        0 => "none",
        1 => "read",
        2 => "write",
        _ => "readwrite",
    }
}

fn memory_effects_text(mask: u8) -> String {
    let arg = mask & 3;
    let inaccessible = (mask >> 2) & 3;
    let other = (mask >> 4) & 3;
    if arg == inaccessible && inaccessible == other {
        return format!("memory({})", memory_modref_name(arg));
    }
    let mut parts = Vec::new();
    if arg != 0 {
        parts.push(format!("argmem: {}", memory_modref_name(arg)));
    }
    if inaccessible != 0 {
        parts.push(format!(
            "inaccessiblemem: {}",
            memory_modref_name(inaccessible)
        ));
    }
    if other != 0 {
        // Legacy intersections only leave "other" set when every location has
        // the same effect, which the branch above already handles.
        return "memory(readwrite)".to_string();
    }
    format!("memory({})", parts.join(", "))
}

fn canonical_memory_attribute(attrs: &[Attribute]) -> Option<String> {
    let mut legacy = None;
    let mut modern = None;
    for attr in attrs {
        let text = attr.0.trim();
        if let Some(mask) = legacy_memory_mask(text) {
            legacy = Some(legacy.map_or(mask, |current: u8| current & mask));
        } else if text.starts_with("memory(") {
            modern = Some(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    let legacy = legacy.map(memory_effects_text);
    match (modern, legacy) {
        (Some(modern), Some(legacy)) if modern != legacy => Some(format!("{modern} {legacy}")),
        (Some(modern), _) => Some(modern),
        (None, Some(legacy)) => Some(legacy),
        (None, None) => None,
    }
}

fn group_reference_attribute(value: u32) -> Attribute {
    let mut text = String::with_capacity(12);
    text.push('#');
    write_u64(&mut text, u64::from(value));
    Attribute(text)
}

struct CanonicalAttributeGroup {
    text: String,
    spans: Option<Vec<(u32, u32)>>,
}

fn canonicalize_attribute_group(attrs: &[Attribute]) -> CanonicalAttributeGroup {
    // A small group with distinct keys is already canonical: skip the map and
    // the per-attribute clones that the general path needs.
    if attrs.len() <= 2
        && attrs.iter().all(|attr| {
            !is_memory_attribute(attr.0.trim())
                && !crate::attrs::is_absent_vscale_range(attr.0.trim())
        })
        && match attrs {
            [] => true,
            [_] => true,
            [first, second] => attribute_key(&first.0) != attribute_key(&second.0),
            _ => false,
        }
    {
        let capacity = attrs.iter().map(|attr| attr.0.len() + 1).sum();
        let mut text = String::with_capacity(capacity);
        let mut spans = Vec::with_capacity(attrs.len());
        for (index, attr) in attrs.iter().enumerate() {
            if index > 0 {
                text.push(' ');
            }
            let start = text.len() as u32;
            text.push_str(&attr.0);
            spans.push((start, text.len() as u32));
        }
        return CanonicalAttributeGroup {
            text,
            spans: Some(spans),
        };
    }
    if attrs.len() <= 4
        && !attrs.iter().any(|attr| {
            let text = attr.0.trim();
            is_memory_attribute(text) || crate::attrs::is_absent_vscale_range(text)
        })
        && attrs.iter().enumerate().all(|(index, attr)| {
            let key = attribute_key(&attr.0);
            attrs[..index]
                .iter()
                .all(|previous| attribute_key(&previous.0) != key)
        })
    {
        let capacity = attrs.iter().map(|attr| attr.0.len() + 1).sum::<usize>();
        let mut text = String::with_capacity(capacity);
        let mut spans = Vec::with_capacity(attrs.len());
        for (index, attr) in attrs.iter().enumerate() {
            if index > 0 {
                text.push(' ');
            }
            let start = text.len() as u32;
            text.push_str(&attr.0);
            spans.push((start, text.len() as u32));
        }
        return CanonicalAttributeGroup {
            text,
            spans: Some(spans),
        };
    }
    let memory = canonical_memory_attribute(attrs);
    let mut entries: Vec<String> = Vec::new();
    // Where each key's entry is: a later attribute with the same key
    // replaces it in place. Searching the entries for each key was
    // quadratic in the size of the group (2,000 took 37 ms, 16,000 2 s).
    let mut positions: FastHashMap<&str, usize> = FastHashMap::default();
    let mut memory_index = None;
    for attr in attrs {
        let text = attr.0.trim();
        if is_memory_attribute(text) {
            memory_index.get_or_insert(entries.len());
            continue;
        }
        if crate::attrs::is_absent_vscale_range(text) {
            continue;
        }
        let key = attribute_key(text);
        if let Some(&index) = positions.get(key) {
            entries[index] = attr.0.clone();
        } else {
            positions.insert(key, entries.len());
            entries.push(attr.0.clone());
        }
    }
    if let Some(memory) = memory {
        match memory_index {
            Some(index) => entries.insert(index, memory),
            None => entries.push(memory),
        }
    }
    CanonicalAttributeGroup {
        text: entries.join(" "),
        spans: None,
    }
}

fn split_attr_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for ch in text.chars() {
        if quoted {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => {
                quoted = true;
                current.push(ch);
            }
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            _ if ch.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        let takes_value = matches!(
            attribute_key(&token),
            "align"
                | "alignstack"
                | "dereferenceable"
                | "dereferenceable_or_null"
                | "allocsize"
                | "vscale_range"
        );
        if takes_value
            && let Some(next) = tokens.peek()
            && !next.contains('(')
            && !next.contains('=')
        {
            let next = tokens.next().expect("peeked token exists");
            out.push(format!("{} {}", token, next));
        } else {
            out.push(token);
        }
    }
    out
}

/// The attributes in the text of an intrinsic's attribute list, in LLVM's
/// order and each once.
fn intrinsic_attributes(text: &str, is_function: bool) -> Vec<Attribute> {
    let mut seen = FastHashSet::default();
    let mut attrs: Vec<Attribute> = split_attr_tokens(text)
        .into_iter()
        .filter(|token| seen.insert(attribute_key(token).to_string()))
        .map(Attribute)
        .collect();
    if is_function && let Some(memory) = canonical_memory_attribute(&attrs) {
        attrs.retain(|attr| !is_memory_attribute(&attr.0));
        attrs.push(Attribute(memory));
    }
    attrs.sort_by_cached_key(|attr| crate::intrinsics::attr_rank(attribute_key(&attr.0)));
    attrs
}

/// `llvm.ctlz` or `llvm.cttz` when `name` is that intrinsic, with or
/// without a type suffix.
fn bit_count_base(name: &str) -> Option<&'static str> {
    ["llvm.ctlz", "llvm.cttz"].into_iter().find(|base| {
        name.strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// Whether a declaration of llvm.ctlz or llvm.cttz with `function`'s
/// type is one C++ upgrades: `UpgradeIntrinsicFunction` replaces a
/// one-argument declaration, and `remangleIntrinsicFunction` a valid
/// `T (T, i1)` one whose name is not the one derived from T.
fn bit_count_needs_upgrade(module: &Module, function: &Function) -> bool {
    let name = module.name(function.name);
    let Some(base) = bit_count_base(name) else {
        return false;
    };
    if !module.types.is_valid(function.ty) {
        return false;
    }
    let Type::Function { params, .. } = module.types.get(function.ty) else {
        return false;
    };
    match params.as_slice() {
        // UpgradeIntrinsicFunction counts the fixed parameters only, and
        // declares `T (T, i1)` whatever T is: the verifier then rejects a
        // T that is not an integer.
        [_] => name != base,
        // remangleIntrinsicFunction needs a valid signature: an integer or
        // integer vector, and no varargs.
        [_, _] => canonical_intrinsic_name(module, function)
            .is_some_and(|canonical| name != canonical.text),
        _ => false,
    }
}

/// A call of an undeclared intrinsic with a type that is no signature of it.
/// An upgrade may still replace the call; else `message` is LLParser's error.
struct UnmatchedIntrinsic {
    id: FuncId,
    message: String,
    span: Span,
}

/// An undeclared intrinsic and what each of its calls needs.
struct ImplicitIntrinsic {
    /// The forward reference that the calls use.
    id: FuncId,
    requested: Symbol,
    calls: Vec<((FuncId, crate::inst::InstId), IntrinsicTarget)>,
    /// The message for each type that is no signature of the intrinsic.
    errors: Vec<(TypeId, String)>,
    /// The forward reference can become the only declaration.
    keeps_declaration: bool,
}

/// The names that LLVM ends with a number: those `Value::setName` gives a
/// function whose wanted name is taken, and those of intrinsics on a struct
/// without a name (`Module::getUniqueIntrinsicName`).
#[derive(Default)]
struct UniqueNames {
    /// The symbol table counts its attempts over all names.
    last: u64,
    /// The number after the last one that a mangled name got.
    next: FastHashMap<Symbol, u32>,
    /// The number of each type with a mangled name.
    numbers: FastHashMap<(Symbol, TypeId), u32>,
}

impl UniqueNames {
    /// The name of an intrinsic's declaration of type `ty`. Functions that
    /// `is_nameless` picks do not count as having their name.
    fn intrinsic_name(
        &mut self,
        module: &mut Module,
        name: &MangledName,
        ty: TypeId,
        is_nameless: impl Fn(FuncId) -> bool,
    ) -> Symbol {
        let base = module.intern(&name.text);
        if !name.has_unnamed {
            return base;
        }
        if let Some(number) = self.numbers.get(&(base, ty)) {
            return module.intern(&format!("{}.{number}", name.text));
        }
        let mut number = self.next.get(&base).copied().unwrap_or(0);
        let symbol = loop {
            let symbol = module.intern(&format!("{}.{number}", name.text));
            let function = module.function_named(symbol).filter(|&id| !is_nameless(id));
            if let Some(function) = function {
                let found = module.functions[function].ty;
                self.numbers.entry((base, found)).or_insert(number);
                if found == ty {
                    break symbol;
                }
            } else if module.global_named(symbol).is_none() {
                break symbol;
            }
            number += 1;
        };
        self.numbers.insert((base, ty), number);
        self.next.insert(base, number + 1);
        symbol
    }

    /// `name`, or `name` and a number when it is taken.
    fn take(&mut self, module: &mut Module, name: &str) -> Symbol {
        // PTX has no dot in identifiers.
        let triple = module.target_triple.as_deref().unwrap_or_default();
        let is_nvptx = matches!(triple.split('-').next(), Some("nvptx" | "nvptx64"));
        let dot = if is_nvptx { "" } else { "." };
        let mut symbol = module.intern(name);
        while module.global_named(symbol).is_some() || module.function_named(symbol).is_some() {
            self.last += 1;
            symbol = module.intern(&format!("{name}{dot}{}", self.last));
        }
        symbol
    }
}

/// The declaration that a call of an undeclared intrinsic gets.
#[derive(Clone, Copy)]
struct IntrinsicTarget {
    name: Symbol,
    ty: TypeId,
    /// The call lacks the `i1` of llvm.ctlz and llvm.cttz.
    add_flag: bool,
    /// The type is no signature of the intrinsic: only an upgrade can give
    /// the call one.
    is_unmatched: bool,
}

/// LLParser's validateEndOfModule for the intrinsics called before any
/// declaration: each call is resolved on its own, from its own function type,
/// and gets the declaration named for its overload types.
///
/// A one-argument llvm.ctlz or llvm.cttz call is upgraded to that declaration
/// with `i1 false` (UpgradeIntrinsicFunction and UpgradeIntrinsicCall). The
/// other upgrades run later. Calls that they may still replace get a
/// declaration of their type, which is returned with
/// `Intrinsic::isSignatureValid`'s message: an error at the first reference
/// to the name if nothing replaces them. The uses are walked newest first,
/// and the first invalid one is reported.
fn resolve_implicit_intrinsics(
    module: &mut Module,
    implicit: &mut FastHashMap<FuncId, Symbol>,
    spans: &FastHashMap<FuncId, Span>,
    unique: &mut UniqueNames,
) -> Result<Vec<UnmatchedIntrinsic>> {
    let mut candidates: Vec<(FuncId, Symbol)> = implicit
        .iter()
        .filter(|(id, _)| {
            let function = &module.functions[**id];
            function.is_declaration
                && module.types.is_valid(function.ty)
                && Intrinsic::lookup(module.name(function.name)).is_some()
        })
        .map(|(id, symbol)| (*id, *symbol))
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    candidates.sort_by(|a, b| module.name(a.1).cmp(module.name(b.1)));
    let wanted: FastHashSet<FuncId> = candidates.iter().map(|(id, _)| *id).collect();
    // Every call to one of these functions, in source order.
    let mut calls: FastHashMap<FuncId, Vec<(FuncId, crate::inst::InstId)>> = FastHashMap::default();
    for owner in module.ordered_functions() {
        let function = &module.functions[owner];
        for (_, block) in function.blocks_in_order() {
            for &inst in &block.insts {
                let data = match &function.insts[inst].kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => data,
                    _ => continue,
                };
                if let OperandKind::Function(callee) = data.callee.kind()
                    && wanted.contains(&callee)
                {
                    calls.entry(callee).or_default().push((owner, inst));
                }
            }
        }
    }
    let mut plans = Vec::with_capacity(candidates.len());
    // How many of the names above a declaration name comes from.
    let mut sources: FastHashMap<Symbol, u32> = FastHashMap::default();
    for (id, requested) in candidates {
        let written = module.functions[id].name;
        let intrinsic = Intrinsic::lookup(module.name(written)).expect("filtered");
        let is_bit_count = bit_count_base(intrinsic.base_name()).is_some();
        let mut plan = Vec::new();
        let mut errors = Vec::new();
        let mut targets: FastHashMap<TypeId, IntrinsicTarget> = FastHashMap::default();
        for call in calls.remove(&id).unwrap_or_default().into_iter().rev() {
            let (InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. }) = &module.functions[call.0].insts[call.1].kind
            else {
                continue;
            };
            let fn_ty = data.fn_ty;
            if let Some(target) = targets.get(&fn_ty) {
                plan.push((call, *target));
                continue;
            }
            let target = match intrinsic.match_signature(&module.types, fn_ty) {
                Ok(overloads) => {
                    let name = intrinsic.mangled_name(&module.types, &overloads);
                    // A forward reference does not have the name yet.
                    let name = unique
                        .intrinsic_name(module, &name, fn_ty, |id| implicit.contains_key(&id));
                    IntrinsicTarget {
                        name,
                        ty: fn_ty,
                        add_flag: false,
                        is_unmatched: false,
                    }
                }
                Err(message) => {
                    let upgraded = if is_bit_count {
                        upgraded_bit_count_call(module, intrinsic, written, fn_ty)?
                    } else {
                        None
                    };
                    if let Some(target) = upgraded {
                        target
                    } else {
                        let span = spans.get(&id).copied().unwrap_or_default();
                        if is_bit_count {
                            return Err(Error::parse_at(message, span));
                        }
                        errors.push((fn_ty, message));
                        IntrinsicTarget {
                            name: written,
                            ty: fn_ty,
                            add_flag: false,
                            is_unmatched: true,
                        }
                    }
                }
            };
            targets.insert(fn_ty, target);
            plan.push((call, target));
        }
        if plan.is_empty() {
            continue;
        }
        let names: FastHashSet<Symbol> = targets.values().map(|target| target.name).collect();
        for name in names {
            *sources.entry(name).or_default() += 1;
        }
        plans.push(ImplicitIntrinsic {
            id,
            requested,
            calls: plan,
            errors,
            keeps_declaration: false,
        });
    }
    for plan in &mut plans {
        // A forward reference with one type and the right name is a
        // declaration of that type already, and keeping it keeps its place.
        let function = &module.functions[plan.id];
        plan.keeps_declaration = sources.get(&function.name) == Some(&1)
            && plan.calls.iter().all(|(_, target)| {
                target.name == function.name && target.ty == function.ty && !target.add_flag
            });
    }
    // A forward reference has no name in C++, so all of them go before the
    // first declaration is made: one spelling's declaration can have the name
    // of another spelling.
    for plan in plans.iter().filter(|plan| !plan.keeps_declaration) {
        implicit.remove(&plan.id);
        module.retire_function(plan.id);
    }
    let mut unmatched = Vec::new();
    let i1 = module.types.int(1);
    // The one declaration that takes the uses of a forward reference.
    let mut moved: FastHashMap<FuncId, FuncId> = FastHashMap::default();
    for plan in plans {
        let ImplicitIntrinsic {
            id,
            requested,
            calls,
            errors,
            keeps_declaration,
        } = plan;
        let span = spans.get(&id).copied().unwrap_or_default();
        if keeps_declaration {
            unmatched.extend(errors.into_iter().map(|(_, message)| UnmatchedIntrinsic {
                id,
                message,
                span,
            }));
            continue;
        }
        // LLParser replaces the forward reference with the declarations it
        // creates, in the order it first needs each one: newest call first.
        // The implicit declarations are moved below in reverse order of
        // creation, so create them in reverse of that order.
        let mut order: Vec<IntrinsicTarget> = Vec::new();
        let mut seen: FastHashSet<TypeId> = FastHashSet::default();
        for (_, target) in &calls {
            if seen.insert(target.ty) {
                order.push(*target);
            }
        }
        let is_only = order.len() == 1;
        let mut targets: FastHashMap<TypeId, FuncId> = FastHashMap::default();
        for target in order.into_iter().rev() {
            let existing = module.function_named(target.name);
            let declaration = match existing {
                Some(existing) if module.functions[existing].ty == target.ty => existing,
                _ => {
                    let mut name = target.name;
                    if let Some(existing) = existing {
                        // getOrInsertDeclaration takes the name from a
                        // declaration with another type, which an upgrade
                        // may still replace. An unmatched one has no claim
                        // to it.
                        let invalid = format!("{}.invalid", module.name(name));
                        let invalid = unique.take(module, &invalid);
                        if target.is_unmatched {
                            name = invalid;
                        } else {
                            module.rename_function(existing, invalid);
                        }
                    }
                    // C++ fails an assertion when a variable has the name
                    // (divergence D-0026).
                    if let Some(global) = module.global_named(name) {
                        let invalid = format!("{}.invalid", module.name(name));
                        let invalid = unique.take(module, &invalid);
                        module.rename_global(global, invalid);
                    }
                    let declaration = module.function_or_insert(name);
                    module.redeclare_function(declaration, target.ty);
                    implicit.insert(declaration, requested);
                    declaration
                }
            };
            if is_only && implicit.contains_key(&declaration) {
                moved.insert(id, declaration);
            }
            targets.insert(target.ty, declaration);
        }
        for (ty, message) in errors {
            let id = targets[&ty];
            unmatched.push(UnmatchedIntrinsic { id, message, span });
        }
        for ((owner, inst), IntrinsicTarget { ty, add_flag, .. }) in calls {
            let target = targets[&ty];
            let flag = add_flag.then(|| Operand::constant(i1, module.const_int(i1, 0)));
            let data = match &mut module.functions[owner].insts[inst].kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            data.callee = Operand::function(ty, target);
            data.fn_ty = ty;
            if let Some(flag) = flag {
                data.args.push(flag);
                if !data.arg_attrs.is_empty() {
                    data.arg_attrs.push(empty_attributes());
                }
            }
        }
    }
    for order in &mut module.use_list_orders {
        if let UseListTarget::Function(id) = &mut order.target
            && let Some(target) = moved.get(id)
        {
            *id = *target;
        }
    }
    Ok(unmatched)
}

/// The declaration for a one-argument call of llvm.ctlz or llvm.cttz, or
/// `None` when C++ does not upgrade it. UpgradeIntrinsicFunction declares
/// `T (T, i1)` for the argument's T; UpgradeIntrinsicCall then needs the call
/// to return T (divergence D-0016).
fn upgraded_bit_count_call(
    module: &mut Module,
    intrinsic: Intrinsic,
    written: Symbol,
    fn_ty: TypeId,
) -> Result<Option<IntrinsicTarget>> {
    let written = module.name(written);
    let Type::Function { ret, params, .. } = module.types.get(fn_ty) else {
        return Ok(None);
    };
    let ([value], ret) = (params.as_slice(), *ret) else {
        return Ok(None);
    };
    let value = *value;
    if written == intrinsic.base_name() {
        return Ok(None);
    }
    if ret != value {
        return Err(crate::nvvm::upgrade_error(
            written,
            &format!(
                "returns '{}' where its upgrade returns '{}'",
                module.types.display_bounded(ret, 512),
                module.types.display_bounded(value, 512)
            ),
        ));
    }
    let name = intrinsic.mangled_name(&module.types, &[value]);
    let i1 = module.types.int(1);
    Ok(Some(IntrinsicTarget {
        name: module.intern(&name.text),
        ty: module.types.function(value, vec![value, i1], false),
        add_flag: true,
        is_unmatched: false,
    }))
}

/// Reports the first call of an undeclared intrinsic that no upgrade has
/// given a valid type.
/// A name has no NUL character, but the name of a target type can have one,
/// and the name of an intrinsic is made of its types (divergence D-0033).
fn check_intrinsic_names(module: &Module) -> Result<()> {
    for (_, function) in module.functions.iter() {
        let name = module.name(function.name);
        if name.starts_with("llvm.") && name.contains('\0') {
            return Err(Error::parse(format!(
                "a target type gives the intrinsic '{}' a name with a NUL character",
                name.escape_default()
            )));
        }
    }
    Ok(())
}

fn check_unmatched_intrinsics(module: &Module, unmatched: Vec<UnmatchedIntrinsic>) -> Result<()> {
    for UnmatchedIntrinsic { id, message, span } in unmatched {
        let function = &module.functions[id];
        let name = module.name(function.name);
        if module.types.is_valid(function.ty)
            && Intrinsic::lookup(name).is_none_or(|intrinsic| {
                intrinsic
                    .match_signature(&module.types, function.ty)
                    .is_err()
                    && !is_upgraded_signature(&module.types, intrinsic, name, function.ty)
            })
        {
            return Err(Error::parse_at(message, span));
        }
    }
    Ok(())
}

fn returns_float_vector(module: &Module, function: &Function) -> bool {
    let Type::Function { ret, .. } = module.types.get(function.ty) else {
        return false;
    };
    matches!(
        module.types.get(*ret),
        Type::Vector { elem, .. } if matches!(module.types.get(*elem), Type::Float(_))
    )
}

/// Adds the attributes LLVM assigns to intrinsic declarations.
///
/// `llvm-as` upgrades legacy intrinsic declarations while parsing. The
/// canonical attribute sets live in `Intrinsics.td`, so the Rust reader applies
/// the same table after the module has been parsed.
fn upgrade_ctlz_signatures(module: &mut Module) -> Result<()> {
    // UpgradeIntrinsicFunction upgrades a declaration that takes one
    // argument, or whose name it remangles (one that is not derived from T,
    // when the declaration already has a valid `T (T, i1)` signature);
    // UpgradeIntrinsicCall then gives that declaration's one-argument calls
    // `i1 false`. A call without the flag to a declaration that needs no
    // upgrade is left as written, and the verifier rejects it as C++ does.
    let mut upgraded: FastHashMap<FuncId, TypeId> = FastHashMap::default();
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in ids {
        let function = &module.functions[id];
        if !function.is_declaration || !bit_count_needs_upgrade(module, function) {
            continue;
        }
        let Type::Function { params, .. } = module.types.get(function.ty) else {
            continue;
        };
        if let [value] = params.as_slice() {
            // getOrInsertDeclaration(ctlz, T) declares `T (T, i1)`, whatever
            // the old declaration returned, with only the intrinsic's own
            // attributes: none of the old declaration's carries over, so a
            // `range` written for the old return type does not either.
            // upgrade_intrinsic_declarations adds the intrinsic's attributes.
            let value = *value;
            let i1 = module.types.int(1);
            let ty = module.types.function(value, vec![value, i1], false);
            let function = &mut module.functions[id];
            function.replace_signature(ty, &[(None, value), (None, i1)]);
            function.ret_attrs = empty_attributes();
            function.attrs = empty_attributes();
            function.set_attr_group(None);
            upgraded.insert(id, ty);
        } else {
            upgraded.insert(id, function.ty);
        }
    }
    if upgraded.is_empty() {
        return Ok(());
    }
    // UpgradeIntrinsicCall builds the new call from the old call's argument,
    // then replaces the old call's uses with it. C++ fails the assertions
    // `Calling a function with a bad signature!` and `replaceAllUses of
    // value with new value of different type!` when the written types
    // differ from the upgraded declaration's; a call kept with its own
    // return type would also lose or gain a result (divergence D-0016).
    for function in module.functions.values() {
        for inst in function.insts.values() {
            let data = match &inst.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            let OperandKind::Function(callee) = data.callee.kind() else {
                continue;
            };
            let Some(&ty) = upgraded.get(&callee) else {
                continue;
            };
            let ([arg], Type::Function { ret, params, .. }) =
                (data.args.as_slice(), module.types.get(ty))
            else {
                continue;
            };
            let name = module.name(module.functions[callee].name);
            let Some(&expected) = params.first() else {
                continue;
            };
            if expected != arg.ty {
                return Err(crate::nvvm::upgrade_error(
                    name,
                    &format!(
                        "passes '{}' where its upgrade takes '{}'",
                        module.types.display_bounded(arg.ty, 512),
                        module.types.display_bounded(expected, 512)
                    ),
                ));
            }
            if data.ret_ty != *ret {
                return Err(crate::nvvm::upgrade_error(
                    name,
                    &format!(
                        "returns '{}' where its upgrade returns '{}'",
                        module.types.display_bounded(data.ret_ty, 512),
                        module.types.display_bounded(*ret, 512)
                    ),
                ));
            }
        }
    }
    let i1 = module.types.int(1);
    let flag = Operand::constant(i1, module.const_int(i1, 0));
    for function in module.functions.values_mut() {
        for inst in function.insts.values_mut() {
            let data = match &mut inst.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            let OperandKind::Function(callee) = data.callee.kind() else {
                continue;
            };
            let Some(&ty) = upgraded.get(&callee) else {
                continue;
            };
            if data.args.len() != 1 {
                continue;
            }
            data.args.push(flag);
            if !data.arg_attrs.is_empty() {
                data.arg_attrs.push(empty_attributes());
            }
            data.fn_ty = ty;
        }
    }
    Ok(())
}

/// Renames legacy intrinsic spellings that only differ by name, keeping each
/// declaration at its source position.
pub fn upgrade_legacy_intrinsic_names(module: &mut Module) {
    fn addrspace_of(module: &Module, ty: TypeId) -> Option<u32> {
        match module.types.get(ty) {
            Type::Pointer(addrspace) => Some(*addrspace),
            Type::Vector { elem, .. } => match module.types.get(*elem) {
                Type::Pointer(addrspace) => Some(*addrspace),
                _ => None,
            },
            _ => None,
        }
    }

    let renames: Vec<(FuncId, String)> = module
        .functions
        .iter()
        .filter_map(|(id, function)| {
            let name = module.name(function.name);
            if name == "llvm.flt.rounds" {
                return Some((id, "llvm.get.rounding".to_string()));
            }
            if let Some(rest) = name.strip_prefix("llvm.aarch64.neon.addp.")
                && returns_float_vector(module, function)
            {
                return Some((id, format!("llvm.aarch64.neon.faddp.{rest}")));
            }
            // Not rev.b16, rev.b32 and rev.b64, which reverse larger elements.
            if let Some(rest) = name.strip_prefix("llvm.aarch64.sve.rev.")
                && rest.starts_with("nxv")
            {
                return Some((id, format!("llvm.vector.reverse.{rest}")));
            }
            if let Some(rest) = name.strip_prefix("llvm.aarch64.sme.ftmopa.")
                && let Some(za) = rest.strip_suffix(".nxv16i8")
            {
                return Some((id, format!("llvm.aarch64.sme.fp8.ftmopa.{za}")));
            }
            if let Some(rest) = name.strip_prefix("llvm.experimental.vector.reduce.v2.") {
                let mut parts: Vec<&str> = rest.split('.').collect();
                if parts.len() >= 2 {
                    parts.remove(parts.len() - 2);
                    return Some((id, format!("llvm.vector.reduce.{}", parts.join("."))));
                }
            }
            if let Some(rest) = name.strip_prefix("llvm.experimental.vector.reduce.") {
                return Some((id, format!("llvm.vector.reduce.{rest}")));
            }
            if let Some(rest) = name.strip_prefix("llvm.wasm.laneselect") {
                return Some((id, format!("llvm.wasm.relaxed.laneselect{rest}")));
            }
            let (prefix, pointer) = if name.starts_with("llvm.experimental.vp.strided.load.") {
                ("llvm.experimental.vp.strided.load.", 0)
            } else if name.starts_with("llvm.experimental.vp.strided.store.") {
                ("llvm.experimental.vp.strided.store.", 1)
            } else {
                return None;
            };
            // The pointer is a parameter; a declaration may have fewer.
            if pointer >= function.param_count() {
                return None;
            }
            let addrspace = addrspace_of(module, function.local_type(pointer as LocalId))?;
            let mut parts: Vec<&str> = name.split('.').collect();
            let before_last = parts.len().checked_sub(2)?;
            if parts[before_last].strip_prefix('p').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            }) {
                return None;
            }
            let suffix = format!("p{addrspace}");
            parts.insert(parts.len() - 1, &suffix);
            let renamed = parts.join(".");
            (renamed != name && name.starts_with(prefix)).then_some((id, renamed))
        })
        .collect();
    rename_declarations(module, renames);
}

fn mem_intrinsic_name(name: &str) -> Option<(String, bool)> {
    let (kind, rest) = ["llvm.memcpy", "llvm.memmove", "llvm.memset"]
        .into_iter()
        .find_map(|kind| name.strip_prefix(kind).map(|rest| (kind, rest)))?;
    // The name was taken from an old declaration (`.invalid`, `.invalid.N`).
    let rest = rest.split(".invalid").next()?;
    let bits = rest.rsplit('.').next()?;
    if !matches!(bits, "i8" | "i16" | "i32" | "i64") {
        return None;
    }
    let pointers = if kind == "llvm.memset" {
        ".p0"
    } else {
        ".p0.p0"
    };
    let old_pointers = if kind == "llvm.memset" {
        [".p0i8.", ".p0."]
    } else {
        [".p0i8.p0i8.", ".p0.p0."]
    };
    if !old_pointers.iter().any(|prefix| rest.starts_with(prefix)) {
        return None;
    }
    Some((format!("{kind}{pointers}.{bits}"), kind == "llvm.memset"))
}

/// The name for a declaration `name` of type `ty`. C++ upgrades every one
/// with five parameters, whatever their types, and names it after them.
fn old_mem_intrinsic_name(module: &Module, name: &str, ty: TypeId) -> Option<(String, bool)> {
    let kind = ["llvm.memcpy", "llvm.memmove", "llvm.memset"]
        .into_iter()
        .find(|kind| {
            name.strip_prefix(kind)
                .is_some_and(|rest| rest.starts_with('.'))
        })?;
    let is_memset = kind == "llvm.memset";
    if module.types.is_valid(ty)
        && let Type::Function { params, .. } = module.types.get(ty)
        && let &[to, from, len, _, _] = params.as_slice()
    {
        let overloads: &[TypeId] = if is_memset {
            &[to, len]
        } else {
            &[to, from, len]
        };
        let mut name = kind.to_string();
        for &ty in overloads {
            name.push('.');
            push_mangled_type(&module.types, ty, &mut name);
        }
        return Some((name, is_memset));
    }
    mem_intrinsic_name(name)
}

/// Upgrades the pre-opaque-pointer mem intrinsics: the pointer mangling is
/// dropped and the alignment operand becomes an `align` attribute.
///
/// C++ asserts on an alignment that is not a power of two or not a constant
/// (divergence D-0032).
pub fn upgrade_mem_intrinsics(module: &mut Module) -> Result<()> {
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let mut upgraded = Vec::new();
    // The declarations that `existing` ones replace. Their uses change in one
    // walk of the module, not one walk each. An `existing` one that has the
    // old signature is upgraded in its own turn.
    let mut merged = Vec::new();
    for id in function_ids {
        if !module.functions[id].is_declaration {
            continue;
        }
        let name = module.name(module.functions[id].name).to_string();
        let old_ty = module.functions[id].ty;
        let Some((new_name, is_memset)) = old_mem_intrinsic_name(module, &name, old_ty) else {
            continue;
        };
        let Type::Function {
            ret,
            params,
            varargs,
        } = module.types.get(old_ty).clone()
        else {
            continue;
        };
        if params.len() == 4 {
            let symbol = module.intern(&new_name);
            if let Some(existing) = module.function_named(symbol)
                && existing != id
            {
                module.retire_function(id);
                module.record_replacement(id, existing, None);
                merged.push((id, existing));
                upgraded.push((existing, old_ty, is_memset));
                continue;
            }
            module.rename_function(id, symbol);
            upgraded.push((id, old_ty, is_memset));
            continue;
        }
        if params.len() != 5 {
            continue;
        }
        let new_params = vec![params[0], params[1], params[2], params[4]];
        let new_ty = module.types.function(ret, new_params.clone(), varargs);
        let symbol = module.intern(&new_name);
        if let Some(existing) = module.function_named(symbol)
            && existing != id
        {
            module.retire_function(id);
            module.record_replacement(id, existing, None);
            merged.push((id, existing));
            upgraded.push((existing, new_ty, is_memset));
            continue;
        }
        module.rename_function(id, symbol);
        let names: Vec<Option<Symbol>> = [0usize, 1, 2, 4]
            .into_iter()
            .map(|index| module.functions[id].local_name(index as u32))
            .collect();
        let old_attrs: Vec<Vec<Attribute>> = [0usize, 1, 2, 4]
            .into_iter()
            .map(|index| module.functions[id].param_attrs(index).to_vec())
            .collect();
        let mut last = old_attrs[3].clone();
        if !last.iter().any(|attr| attr.0 == "immarg") {
            last.push(Attribute("immarg".to_string()));
        }
        let signature: Vec<(Option<Symbol>, TypeId)> =
            names.into_iter().zip(new_params.iter().copied()).collect();
        module.functions[id].replace_signature(new_ty, &signature);
        for (index, attrs) in old_attrs.iter().take(3).enumerate() {
            module.functions[id].set_param_attrs(index, Arc::new(attrs.clone()));
        }
        module.functions[id].set_param_attrs(3, Arc::new(last));
        upgraded.push((id, new_ty, is_memset));
    }
    if upgraded.is_empty() {
        return Ok(());
    }
    module.redirect_functions(&merged);
    let upgraded: FastHashMap<FuncId, (TypeId, bool)> = upgraded
        .into_iter()
        .map(|(id, ty, is_memset)| (id, (ty, is_memset)))
        .collect();
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for fid in function_ids {
        if module.functions[fid].is_declaration {
            continue;
        }
        let blocks: Vec<crate::function::BlockId> = module.functions[fid]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        for block in blocks {
            let insts = module.functions[fid].blocks[block].insts.clone();
            for inst in insts {
                let call = match &module.functions[fid].insts[inst].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => match data.callee.kind() {
                        OperandKind::Function(callee) => {
                            upgraded.get(&callee).map(|&(ty, is_memset)| {
                                (ty, is_memset, data.args.clone(), data.arg_attrs.clone())
                            })
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let Some((new_ty, is_memset, args, attrs)) = call else {
                    continue;
                };
                if args.len() != 5 || attrs.len() != 5 {
                    continue;
                }
                let align = match args[3].kind() {
                    OperandKind::Const(id) => match module.constant(id).kind {
                        crate::constant::ConstKind::Int(value) => {
                            let align = u64::try_from(value).ok();
                            align.filter(|align| *align <= MAX_ALIGNMENT)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let align = align
                    .filter(|align| *align == 0 || align.is_power_of_two())
                    .ok_or_else(|| {
                        Error::parse("memory intrinsic call has no alignment to upgrade")
                    })?;
                // `setDestAlignment` and `setSourceAlignment` replace the
                // alignment, or remove it.
                let aligned = |attrs: &Arc<Vec<Attribute>>| {
                    let mut attrs = attrs.as_ref().clone();
                    attrs.retain(|attr| attribute_key(&attr.0) != "align");
                    if align != 0 {
                        attrs.push(alignment_attribute(align));
                    }
                    crate::attrs::sort_attributes(&mut attrs);
                    into_attributes(attrs)
                };
                let first = aligned(&attrs[0]);
                let second = if is_memset {
                    Arc::clone(&attrs[1])
                } else {
                    aligned(&attrs[1])
                };
                let new_args = vec![args[0], args[1], args[2], args[4]];
                let new_attrs = vec![first, second, Arc::clone(&attrs[2]), Arc::clone(&attrs[4])];
                // C++ makes a new call, which keeps the attributes and the
                // place in the source.
                let function = &mut module.functions[fid];
                if let InstKind::Call { tail, data } = &mut function.insts[inst].kind {
                    *tail = TailKind::None;
                    data.args = new_args;
                    data.arg_attrs = new_attrs;
                    data.fn_ty = new_ty;
                    data.fastmath = Default::default();
                    data.calling_conv = 0;
                    data.operand_bundles.clear();
                    function
                        .inst_metadata
                        .set_metadata_other_than_dbg(inst, Vec::new());
                }
            }
        }
    }
    Ok(())
}

fn bf16_intrinsic_name(name: &str) -> Option<String> {
    let (prefix, rest) = ["llvm.arm.neon.", "llvm.aarch64.neon."]
        .into_iter()
        .find_map(|prefix| name.strip_prefix(prefix).map(|rest| (prefix, rest)))?;
    let upgraded = match rest {
        "bfdot.v2f32.v8i8" => "bfdot.v2f32.v4bf16",
        "bfdot.v4f32.v16i8" => "bfdot.v4f32.v8bf16",
        "bfmmla.v4f32.v16i8" => "bfmmla",
        "bfmlalb.v4f32.v16i8" => "bfmlalb",
        "bfmlalt.v4f32.v16i8" => "bfmlalt",
        _ => return None,
    };
    Some(format!("{prefix}{upgraded}"))
}

fn bf16_vector_type(module: &mut Module, ty: TypeId) -> Option<TypeId> {
    let (elem, len) = match *module.types.get(ty) {
        Type::Vector {
            elem,
            len,
            scalable: false,
        } => (elem, len),
        _ => return None,
    };
    if !matches!(module.types.get(elem), Type::Int(8)) || !len.is_multiple_of(2) {
        return None;
    }
    let bfloat = module.types.float(crate::ty::FloatKind::BFloat);
    Some(module.types.vector(bfloat, len / 2, false))
}

/// Upgrades the old bf16 intrinsics whose vector operands used `<N x i8>`
/// instead of `<N/2 x bfloat>`.
pub fn upgrade_bf16_intrinsics(module: &mut Module) {
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let mut upgraded = Vec::new();
    // The declarations that `existing` ones replace. Their uses change in one
    // walk of the module, not one walk each. An `existing` one that has the
    // old signature is upgraded in its own turn.
    let mut merged = Vec::new();
    for id in function_ids {
        if !module.functions[id].is_declaration {
            continue;
        }
        let name = module.name(module.functions[id].name).to_string();
        let Some(new_name) = bf16_intrinsic_name(&name) else {
            continue;
        };
        let old_ty = module.functions[id].ty;
        let Type::Function {
            ret,
            params,
            varargs,
        } = module.types.get(old_ty).clone()
        else {
            continue;
        };
        let mut new_params = Vec::with_capacity(params.len());
        let mut changed = false;
        for param in params {
            match bf16_vector_type(module, param) {
                Some(ty) => {
                    new_params.push(ty);
                    changed = true;
                }
                None => new_params.push(param),
            }
        }
        if !changed {
            continue;
        }
        let new_ty = module.types.function(ret, new_params.clone(), varargs);
        let symbol = module.intern(&new_name);
        if let Some(existing) = module.function_named(symbol)
            && existing != id
        {
            module.retire_function(id);
            module.record_replacement(id, existing, None);
            merged.push((id, existing));
            upgraded.push((existing, new_ty, new_params));
            continue;
        }
        module.rename_function(id, symbol);
        module.functions[id].ty = new_ty;
        for (index, ty) in new_params.iter().enumerate() {
            module.functions[id].set_local_type(index as u32, *ty);
        }
        upgraded.push((id, new_ty, new_params));
    }
    if upgraded.is_empty() {
        return;
    }
    module.redirect_functions(&merged);
    let upgraded: FastHashMap<FuncId, (TypeId, Vec<TypeId>)> = upgraded
        .into_iter()
        .map(|(id, ty, params)| (id, (ty, params)))
        .collect();
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for fid in function_ids {
        if module.functions[fid].is_declaration {
            continue;
        }
        let blocks: Vec<crate::function::BlockId> = module.functions[fid]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        let mut next_slot = 0u32;
        for local in 0..module.functions[fid].locals.len() {
            let Some(name) = module.functions[fid].local_name(local as u32) else {
                continue;
            };
            if let Some(slot) = module
                .name(name)
                .strip_prefix(crate::function::LOCAL_SLOT_PREFIX)
                .and_then(|text| text.parse::<u32>().ok())
            {
                next_slot = next_slot.max(slot + 1);
            }
        }
        for block in blocks {
            let original = module.functions[fid].blocks[block].insts.clone();
            let mut reordered = Vec::with_capacity(original.len());
            for inst in original {
                let call = match &module.functions[fid].insts[inst].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => match data.callee.kind() {
                        OperandKind::Function(callee) => upgraded
                            .get(&callee)
                            .map(|(ty, params)| (*ty, params.clone(), data.args.clone())),
                        _ => None,
                    },
                    _ => None,
                };
                let Some((new_ty, params, args)) = call else {
                    reordered.push(inst);
                    continue;
                };
                let mut new_args = args.clone();
                let mut pending = Vec::new();
                for (position, arg) in args.iter().enumerate() {
                    let Some(target) = params.get(position).copied() else {
                        continue;
                    };
                    if target == arg.ty {
                        continue;
                    }
                    let kind = InstKind::Cast {
                        op: crate::CastOp::BitCast,
                        value: *arg,
                        to: target,
                        flags: 0,
                    };
                    let name = module.intern(&format!(
                        "{}{next_slot}",
                        crate::function::LOCAL_SLOT_PREFIX
                    ));
                    next_slot += 1;
                    let cast = module.functions[fid].add_inst(block, crate::Instruction::new(kind));
                    let local = module.functions[fid].add_local(Some(name), target, cast);
                    module.functions[fid].set_local_name_is_slot(local, true);
                    module.functions[fid].set_inst_result(cast, Some(local));
                    new_args[position] = Operand::local(target, local);
                    pending.push(cast);
                }
                match &mut module.functions[fid].insts[inst].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => {
                        data.args = new_args;
                        data.fn_ty = new_ty;
                    }
                    _ => {}
                }
                reordered.extend(pending);
                reordered.push(inst);
            }
            module.functions[fid].blocks[block].insts = reordered;
        }
    }
    module.renumber_unnamed_locals();
}

/// Upgrades the pre-pointer-overload masked intrinsics: the alignment operand
/// becomes a parameter attribute and the pointer address space joins the name.
fn upgrade_masked_intrinsics(module: &mut Module) -> core::result::Result<(), ParseError> {
    fn base(name: &str) -> Option<(&'static str, usize, Option<usize>)> {
        const KINDS: &[(&str, usize, Option<usize>)] = &[
            ("llvm.masked.load", 0, Some(1)),
            ("llvm.masked.store", 1, Some(2)),
            ("llvm.masked.gather", 0, Some(1)),
            ("llvm.masked.scatter", 1, Some(2)),
            ("llvm.masked.expandload", 0, None),
            ("llvm.masked.compressstore", 1, None),
        ];
        KINDS.iter().find_map(|(kind, ptr, align)| {
            let rest = name.strip_prefix(kind)?;
            (rest.is_empty() || rest.starts_with('.')).then_some((*kind, *ptr, *align))
        })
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

    let declarations: Vec<(FuncId, String)> = module
        .functions
        .iter()
        .filter(|(_, function)| function.is_declaration)
        .filter_map(|(id, function)| {
            let name = module.name(function.name).to_string();
            let (_, ptr_index, _) = base(&name)?;
            // A malformed declaration may lack the pointer parameter. C++
            // remangles only a declaration whose signature matches the
            // intrinsic, so it leaves this one alone too.
            if ptr_index >= function.param_count() {
                return None;
            }
            let addrspace = pointer_addrspace(module, function.local_type(ptr_index as u32))?;
            let last = name.rsplit('.').next().unwrap_or("");
            let encoded = last.ends_with(&format!("p{addrspace}"));
            (!encoded).then(|| (id, format!("{name}.p{addrspace}")))
        })
        .collect();
    let mut merges = Vec::new();
    for (id, canonical) in declarations {
        let canonical = module.intern(&canonical);
        if let Some(existing) = module.function_named(canonical) {
            if existing != id {
                merges.push((id, existing));
            }
        } else {
            module.rename_function(id, canonical);
        }
    }
    module.merge_functions(&merges);

    struct AlignUpgrade {
        function: FuncId,
        inst: crate::inst::InstId,
        remove: usize,
        pointer: usize,
        align: u64,
        ret_ty: TypeId,
        arg_tys: Vec<TypeId>,
        varargs: bool,
    }
    let mut upgrades = Vec::new();
    for (function_id, function) in module.functions.iter() {
        if function.is_declaration {
            continue;
        }
        let block_ids: Vec<BlockId> = function.blocks_in_order().map(|(id, _)| id).collect();
        for block in block_ids {
            for &inst in &function.blocks[block].insts {
                let InstKind::Call { data, .. } = &function.insts[inst].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let name = module.name(module.functions[callee].name);
                let Some((kind, pointer, align_index)) = base(name) else {
                    continue;
                };
                let Some(remove) = align_index.filter(|index| {
                    matches!(
                        data.args.get(*index).map(|arg| module.types.get(arg.ty)),
                        Some(Type::Int(32))
                    )
                }) else {
                    continue;
                };
                let align = match data.args[remove].kind() {
                    OperandKind::Const(id) => match module.constant(id).kind {
                        crate::constant::ConstKind::Int(value) => u64::try_from(value).ok(),
                        _ => None,
                    },
                    _ => None,
                };
                // UpgradeIntrinsicCall stops at an alignment it cannot use;
                // without one, a vector of pointers has that of the element.
                let align = match (align, kind) {
                    (Some(0), "llvm.masked.gather" | "llvm.masked.scatter") => {
                        let value = if pointer == 0 {
                            data.ret_ty
                        } else {
                            data.args[0].ty
                        };
                        match module.types.get(value) {
                            Type::Vector { elem, .. } => module.abi_alignment(*elem),
                            _ => module.abi_alignment(value),
                        }
                    }
                    (Some(0), _) => {
                        return Err(Error::fatal_usage("Invalid zero alignment argument"));
                    }
                    (Some(align), _) if align.is_power_of_two() => align,
                    _ => return Err(Error::fatal_usage("Invalid alignment argument")),
                };
                let arg_tys = data
                    .args
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != remove)
                    .map(|(_, arg)| arg.ty)
                    .collect();
                let varargs = matches!(
                    module.types.get(data.fn_ty),
                    Type::Function { varargs: true, .. }
                );
                upgrades.push(AlignUpgrade {
                    function: function_id,
                    inst,
                    remove,
                    pointer,
                    align,
                    ret_ty: data.ret_ty,
                    arg_tys,
                    varargs,
                });
            }
        }
    }
    for upgrade in upgrades {
        let fn_ty = module
            .types
            .function(upgrade.ret_ty, upgrade.arg_tys.clone(), upgrade.varargs);
        let function = &mut module.functions[upgrade.function];
        let InstKind::Call { data, .. } = &mut function.insts[upgrade.inst].kind else {
            continue;
        };
        data.args.remove(upgrade.remove);
        if upgrade.remove < data.arg_attrs.len() {
            data.arg_attrs.remove(upgrade.remove);
        }
        // CreateMaskedLoad and the others make a call with this attribute
        // alone; the upgrade keeps the metadata, `tail` and the fast-math
        // flags.
        data.attrs = empty_attributes();
        data.attr_group = None;
        data.ret_attrs = empty_attributes();
        data.calling_conv = 0;
        data.operand_bundles.clear();
        for (index, attrs) in data.arg_attrs.iter_mut().enumerate() {
            *attrs = if index == upgrade.pointer {
                into_attributes(vec![alignment_attribute(upgrade.align)])
            } else {
                empty_attributes()
            };
        }
        data.fn_ty = fn_ty;
        if let OperandKind::Function(id) = data.callee.kind() {
            data.callee = Operand::function(fn_ty, id);
        }
        let params: Vec<(Option<Symbol>, TypeId)> =
            upgrade.arg_tys.iter().map(|ty| (None, *ty)).collect();
        let callee = match data.callee.kind() {
            OperandKind::Function(id) => id,
            _ => continue,
        };
        let declaration = &mut module.functions[callee];
        if declaration.is_declaration
            && (declaration.param_count() != params.len() || declaration.ty != fn_ty)
        {
            declaration.replace_signature(fn_ty, &params);
        }
    }

    // C++ upgrades the declaration, so one that nothing calls changes too.
    let unused: Vec<(FuncId, usize)> = module
        .functions
        .iter()
        .filter(|(_, function)| function.is_declaration && function.param_count() == 4)
        .filter_map(|(id, function)| {
            let remove = base(module.name(function.name))?.2?;
            let align = module.types.get(function.local_type(remove as u32));
            matches!(align, Type::Int(32)).then_some((id, remove))
        })
        .collect();
    for (id, remove) in unused {
        let function = &module.functions[id];
        let Type::Function { ret, varargs, .. } = *module.types.get(function.ty) else {
            continue;
        };
        let mut params: Vec<TypeId> = (0..4).map(|index| function.local_type(index)).collect();
        params.remove(remove);
        let fn_ty = module.types.function(ret, params.clone(), varargs);
        let params: Vec<(Option<Symbol>, TypeId)> = params.iter().map(|ty| (None, *ty)).collect();
        module.functions[id].replace_signature(fn_ty, &params);
    }
    Ok(())
}

pub fn upgrade_annotation_intrinsics(module: &mut Module) -> bool {
    fn addrspace(module: &Module, ty: TypeId) -> Option<u32> {
        match module.types.get(ty) {
            Type::Pointer(addrspace) => Some(*addrspace),
            _ => None,
        }
    }

    struct Upgrade {
        canonical: String,
        params: Vec<TypeId>,
    }

    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let mut upgrades = Vec::new();
    for id in ids {
        let function = &module.functions[id];
        if !function.is_declaration
            || !module.types.is_valid(function.ty)
            || !(1..=4).contains(&function.param_count())
        {
            continue;
        }
        let name = module.name(function.name).to_string();
        let old: Vec<TypeId> = (0..function.param_count() as u32)
            .map(|index| function.local_type(index))
            .collect();
        let (canonical, append) = if matches!(
            name.as_str(),
            "llvm.va_start" | "llvm.va_end" | "llvm.va_copy" | "llvm.eh.typeid.for"
        ) {
            let Some(arg_as) = addrspace(module, old[0]) else {
                continue;
            };
            (format!("{name}.p{arg_as}"), None)
        } else if let Some(rest) = name.strip_prefix("llvm.experimental.vector.insert.") {
            (format!("llvm.vector.insert.{rest}"), None)
        } else if let Some(rest) = name.strip_prefix("llvm.experimental.vector.extract.")
            && !rest.starts_with("last.active.")
        {
            (format!("llvm.vector.extract.{rest}"), None)
        } else if let Some(rest) = name.strip_prefix("llvm.experimental.vector.interleave2.") {
            (format!("llvm.vector.interleave2.{rest}"), None)
        } else if let Some(rest) = name.strip_prefix("llvm.experimental.vector.deinterleave2.") {
            (format!("llvm.vector.deinterleave2.{rest}"), None)
        } else if name.starts_with("llvm.powi.")
            && function.param_count() == 2
            && !name.ends_with(".i32")
            && matches!(module.types.get(old[1]), Type::Int(32))
        {
            (format!("{name}.i32"), None)
        } else if name.starts_with("llvm.objectsize.")
            && function.param_count() == 3
            && old[0] != old[1]
        {
            let Type::Function { ret, .. } = module.types.get(function.ty) else {
                continue;
            };
            let Some(arg_as) = addrspace(module, old[0]) else {
                continue;
            };
            (
                format!(
                    "llvm.objectsize.{}.p{arg_as}",
                    mangle_type(&module.types, *ret)
                ),
                Some((module.types.int(1), Some(0))),
            )
        } else if name == "llvm.var.annotation" && function.param_count() == 4 {
            let (Some(first), Some(second)) =
                (addrspace(module, old[0]), addrspace(module, old[1]))
            else {
                continue;
            };
            (
                format!("llvm.var.annotation.p{first}.p{second}"),
                Some((old[1], None)),
            )
        } else if name.starts_with("llvm.ptr.annotation.") && function.param_count() == 4 {
            let (Some(first), Some(second)) =
                (addrspace(module, old[0]), addrspace(module, old[1]))
            else {
                continue;
            };
            (
                format!("llvm.ptr.annotation.p{first}.p{second}"),
                Some((old[1], None)),
            )
        } else if name.starts_with("llvm.annotation.") {
            if name.rsplit('.').next().is_some_and(|last| {
                last.strip_prefix('p').is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                })
            }) {
                continue;
            }
            let Type::Function { ret, .. } = module.types.get(function.ty) else {
                continue;
            };
            let Some(arg_as) = old.get(1).and_then(|&ty| addrspace(module, ty)) else {
                continue;
            };
            (
                format!(
                    "llvm.annotation.{}.p{arg_as}",
                    mangle_type(&module.types, *ret)
                ),
                None,
            )
        } else {
            continue;
        };
        let mut params = old;
        if let Some((ty, _)) = append {
            params.push(ty);
        }
        upgrades.push((id, Upgrade { canonical, params }));
    }
    if upgrades.is_empty() {
        return false;
    }

    let mut merges = Vec::new();
    let mut retired = Vec::new();
    for (id, upgrade) in upgrades {
        let Type::Function { ret, varargs, .. } = module.types.get(module.functions[id].ty) else {
            continue;
        };
        let fn_ty = module
            .types
            .function(*ret, upgrade.params.clone(), *varargs);
        let symbol = module.intern(&upgrade.canonical);
        if let Some(existing) = module.function_named(symbol) {
            module.functions[existing].replace_signature(
                fn_ty,
                &upgrade
                    .params
                    .iter()
                    .map(|ty| (None, *ty))
                    .collect::<Vec<_>>(),
            );
            if existing != id {
                merges.push((id, existing));
            }
        } else {
            let mut function = module.functions[id].clone();
            function.name = symbol;
            function.is_declaration = true;
            function.is_placeholder = false;
            function.replace_signature(
                fn_ty,
                &upgrade
                    .params
                    .iter()
                    .map(|ty| (None, *ty))
                    .collect::<Vec<_>>(),
            );
            let new_id = module.function_or_insert(symbol);
            module.functions[new_id] = function;
            merges.push((id, new_id));
            retired.push(id);
        }
    }
    module.merge_functions(&merges);
    for id in retired {
        module.retire_function(id);
    }

    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in ids {
        if module.functions[id].is_declaration {
            continue;
        }
        let block_ids: Vec<BlockId> = module.functions[id]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        for block in block_ids {
            let insts = module.functions[id].blocks[block].insts.clone();
            for inst in insts {
                let InstKind::Call { data, .. } = &module.functions[id].insts[inst].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let name = module.name(module.functions[callee].name);
                let append = if (name.starts_with("llvm.var.annotation")
                    || name.starts_with("llvm.ptr.annotation."))
                    && data.args.len() == 4
                    && module.functions[callee].param_count() == 5
                {
                    Some((module.functions[callee].local_type(4), None))
                } else if name.starts_with("llvm.objectsize.")
                    && data.args.len() < 4
                    && module.functions[callee].param_count() == 4
                {
                    Some((module.functions[callee].local_type(3), Some(0)))
                } else {
                    None
                };
                let Some((append_ty, int_value)) = append else {
                    continue;
                };
                let Type::Function { ret, varargs, .. } =
                    module.types.get(module.functions[callee].ty)
                else {
                    continue;
                };
                let ret = *ret;
                let varargs = *varargs;
                let params: Vec<TypeId> = (0..module.functions[callee].param_count() as u32)
                    .map(|index| module.functions[callee].local_type(index))
                    .collect();
                let fn_ty = module.types.function(ret, params.clone(), varargs);
                let appended = match int_value {
                    Some(value) => Operand::constant(append_ty, module.const_int(append_ty, value)),
                    None => Operand::constant(append_ty, module.const_null(append_ty)),
                };
                let InstKind::Call { data, .. } = &mut module.functions[id].insts[inst].kind else {
                    continue;
                };
                while data.args.len() < params.len() {
                    data.args.push(appended);
                    data.arg_attrs.push(Arc::new(Vec::new()));
                }
                data.fn_ty = fn_ty;
                data.callee = Operand::function(fn_ty, callee);
            }
        }
    }
    true
}

/// The calls in the module, grouped by callee. Upgrades that rewrite every
/// call to one declaration build this once instead of rescanning every
/// function for each declaration.
fn call_sites_by_callee(
    module: &Module,
) -> FastHashMap<FuncId, Vec<(FuncId, crate::inst::InstId)>> {
    let mut sites: FastHashMap<FuncId, Vec<(FuncId, crate::inst::InstId)>> = FastHashMap::default();
    for (fid, function) in module.functions.iter() {
        for (inst, instruction) in function.insts.iter() {
            let data = match &instruction.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            if let OperandKind::Function(callee) = data.callee.kind() {
                sites.entry(callee).or_default().push((fid, inst));
            }
        }
    }
    sites
}

fn upgrade_coro_end_intrinsic(module: &mut Module) {
    if !module.functions.iter().any(|(_, function)| {
        module.name(function.name) == "llvm.coro.end" && function.param_count() == 2
    }) {
        return;
    }
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let call_sites = call_sites_by_callee(module);
    let token_ty = module.types.token();
    let none = module.const_null(token_ty);
    for id in ids {
        if module.name(module.functions[id].name) != "llvm.coro.end" {
            continue;
        }
        let ty = module.functions[id].ty;
        let Type::Function { ret, params, .. } = module.types.get(ty).clone() else {
            continue;
        };
        if params.len() != 2 {
            continue;
        }
        let new_ty = module
            .types
            .function(ret, vec![params[0], params[1], token_ty], false);
        let signature: Vec<(Option<Symbol>, TypeId)> =
            vec![(None, params[0]), (None, params[1]), (None, token_ty)];
        module.functions[id].replace_signature(new_ty, &signature);
        if let Some(sites) = call_sites.get(&id) {
            for &(fid, inst) in sites {
                let (InstKind::Call { data, .. } | InstKind::Invoke { data, .. }) =
                    &mut module.functions[fid].insts[inst].kind
                else {
                    continue;
                };
                if data.args.len() != 2 {
                    continue;
                }
                data.args.push(Operand::constant(token_ty, none));
                data.fn_ty = new_ty;
            }
        }
    }
}

fn upgrade_objectsize_intrinsics(module: &mut Module) {
    if !module
        .functions
        .iter()
        .any(|(_, function)| module.name(function.name).starts_with("llvm.objectsize."))
    {
        return;
    }
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let call_sites = call_sites_by_callee(module);
    let i1_ty = module.types.int(1);
    let false_value = module.const_int(i1_ty, 0);
    let overload = |module: &Module, id: FuncId| -> Option<(u32, u32)> {
        let Type::Function { ret, params, .. } = module.types.get(module.functions[id].ty) else {
            return None;
        };
        let Type::Int(width) = module.types.get(*ret) else {
            return None;
        };
        let Type::Pointer(addrspace) = module.types.get(*params.first()?) else {
            return None;
        };
        Some((*width, *addrspace))
    };
    let mut canonical: FastHashMap<(u32, u32), FuncId> = FastHashMap::default();
    for &id in &ids {
        let name = module.name(module.functions[id].name);
        if !name.starts_with("llvm.objectsize.") {
            continue;
        }
        let ty = module.functions[id].ty;
        if !module.types.is_valid(ty) {
            continue;
        }
        let Type::Function { params, .. } = module.types.get(ty) else {
            continue;
        };
        if params.len() == 4
            && let Some(key) = overload(module, id)
        {
            canonical.entry(key).or_insert(id);
        }
    }
    for id in ids {
        let name = module.name(module.functions[id].name).to_string();
        if !name.starts_with("llvm.objectsize.") {
            continue;
        }
        let ty = module.functions[id].ty;
        if !module.types.is_valid(ty) {
            continue;
        }
        let Type::Function { ret, params, .. } = module.types.get(ty).clone() else {
            continue;
        };
        if params.len() == 4 {
            continue;
        }
        if params.len() != 2 && params.len() != 3 {
            continue;
        }
        let Type::Int(width) = module.types.get(ret) else {
            continue;
        };
        let Some(&first_param) = params.first() else {
            continue;
        };
        let Type::Pointer(addrspace) = module.types.get(first_param) else {
            continue;
        };
        let renamed = format!("llvm.objectsize.i{width}.p{addrspace}");
        let key = (*width, *addrspace);
        if let Some(&existing) = canonical.get(&key) {
            let existing_ty = module.functions[existing].ty;
            if let Some(sites) = call_sites.get(&id) {
                for &(fid, inst) in sites {
                    let (InstKind::Call { data, .. } | InstKind::Invoke { data, .. }) =
                        &mut module.functions[fid].insts[inst].kind
                    else {
                        continue;
                    };
                    data.callee = Operand::function(existing_ty, existing);
                    while data.args.len() < 4 {
                        data.args.push(Operand::constant(i1_ty, false_value));
                    }
                    data.fn_ty = existing_ty;
                }
            }
            module.retire_function(id);
            module.record_replacement(id, existing, None);
            continue;
        }
        let symbol = module.intern(&renamed);
        module.rename_function(id, symbol);
        let mut new_params = params.clone();
        while new_params.len() < 4 {
            new_params.push(i1_ty);
        }
        let new_ty = module.types.function(ret, new_params.clone(), false);
        let signature: Vec<(Option<Symbol>, TypeId)> =
            new_params.iter().map(|ty| (None, *ty)).collect();
        module.functions[id].replace_signature(new_ty, &signature);
        if let Some(sites) = call_sites.get(&id) {
            for &(fid, inst) in sites {
                let (InstKind::Call { data, .. } | InstKind::Invoke { data, .. }) =
                    &mut module.functions[fid].insts[inst].kind
                else {
                    continue;
                };
                while data.args.len() < 4 {
                    data.args.push(Operand::constant(i1_ty, false_value));
                }
                data.fn_ty = new_ty;
            }
        }
        canonical.insert(key, id);
    }
}
fn remove_stackprotectorcheck(module: &mut Module) {
    let symbol = module.intern("llvm.stackprotectorcheck");
    let Some(id) = module.function_named(symbol) else {
        return;
    };
    for function in module.functions.values_mut() {
        let blocks: Vec<BlockId> = function.blocks.iter().map(|(id, _)| id).collect();
        for block in blocks {
            let insts = &function.insts;
            let removed: FastHashSet<crate::inst::InstId> = function.blocks[block]
                .insts
                .iter()
                .copied()
                .filter(|inst| {
                    matches!(
                        &insts[*inst].kind,
                        InstKind::Call { data, .. }
                            if data.callee.kind() == OperandKind::Function(id)
                    )
                })
                .collect();
            function.remove_insts(block, &removed);
        }
    }
    module.retire_function(id);
}

fn upgrade_vector_splice(module: &mut Module) {
    struct Old {
        id: FuncId,
        suffix: String,
        ty: TypeId,
    }

    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let mut olds = Vec::new();
    for id in ids {
        if !module.functions[id].is_declaration {
            continue;
        }
        let name = module.name(module.functions[id].name).to_string();
        let Some(rest) = ["llvm.experimental.vector.splice", "llvm.vector.splice"]
            .into_iter()
            .find_map(|base| name.strip_prefix(base))
        else {
            continue;
        };
        let suffix = match rest.strip_prefix('.') {
            Some(suffix) if suffix.starts_with("left") || suffix.starts_with("right") => continue,
            Some("") => None,
            Some(suffix) => Some(suffix.to_string()),
            None if rest.is_empty() => None,
            None => continue,
        };
        let suffix = match suffix {
            Some(suffix) => suffix,
            None => {
                if module.functions[id].param_count() == 0 {
                    module.retire_function(id);
                    continue;
                }
                let Some(first) = module.functions[id].local_type(0).into() else {
                    continue;
                };
                mangle_type(&module.types, first)
            }
        };
        olds.push(Old {
            id,
            suffix,
            ty: module.functions[id].ty,
        });
    }
    if olds.is_empty() {
        return;
    }
    let old_index: FastHashMap<FuncId, usize> = olds
        .iter()
        .enumerate()
        .map(|(index, old)| (old.id, index))
        .collect();

    let mut handled = FastHashSet::default();
    let mut called = FastHashSet::default();
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for fid in function_ids {
        if module.functions[fid].is_declaration {
            continue;
        }
        let blocks: Vec<BlockId> = module.functions[fid]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        for block in blocks {
            let insts = module.functions[fid].blocks[block].insts.clone();
            for inst in insts {
                let callee = {
                    let function = &module.functions[fid];
                    let InstKind::Call { data, .. } = &function.insts[inst].kind else {
                        continue;
                    };
                    let OperandKind::Function(callee) = data.callee.kind() else {
                        continue;
                    };
                    callee
                };
                let Some(&old_index) = old_index.get(&callee) else {
                    continue;
                };
                let old = &olds[old_index];
                called.insert(old.id);
                let (negative, offset) = {
                    let function = &module.functions[fid];
                    let InstKind::Call { data, .. } = &function.insts[inst].kind else {
                        continue;
                    };
                    if data.args.len() < 3 {
                        continue;
                    }
                    let OperandKind::Const(value) = data.args[2].kind() else {
                        continue;
                    };
                    let ConstKind::Int(bits) = module.constant(value).kind else {
                        continue;
                    };
                    let signed = bits as u32 as i32;
                    (signed < 0, signed.unsigned_abs())
                };
                let side = if negative { "right" } else { "left" };
                let target = format!("llvm.vector.splice.{side}.{}", old.suffix);
                let symbol = module.intern(&target);
                let target_id = match module.function_named(symbol) {
                    Some(existing) => existing,
                    None => {
                        let target_id = module.function_or_insert(symbol);
                        let declaration = &mut module.functions[target_id];
                        declaration.is_declaration = true;
                        declaration.is_placeholder = false;
                        let Type::Function { params, .. } = module.types.get(old.ty).clone() else {
                            continue;
                        };
                        let signature: Vec<(Option<Symbol>, TypeId)> =
                            params.iter().map(|ty| (None, *ty)).collect();
                        declaration.replace_signature(old.ty, &signature);
                        target_id
                    }
                };
                let new_arg = {
                    let function = &module.functions[fid];
                    let InstKind::Call { data, .. } = &function.insts[inst].kind else {
                        continue;
                    };
                    let ty = data.args[2].ty;
                    negative
                        .then(|| Operand::constant(ty, module.const_int(ty, u128::from(offset))))
                };
                let function = &mut module.functions[fid];
                let InstKind::Call { data, .. } = &mut function.insts[inst].kind else {
                    continue;
                };
                if let Some(new_arg) = new_arg {
                    data.args[2] = new_arg;
                }
                data.callee = Operand::function(old.ty, target_id);
                data.fn_ty = old.ty;
                handled.insert(old.id);
                module.record_replacement(old.id, target_id, Some(fid));
            }
        }
    }
    for old in olds {
        if handled.contains(&old.id) || !called.contains(&old.id) {
            module.retire_function(old.id);
        }
    }
}
fn upgrade_x86_mask3_intrinsics(module: &mut Module) {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        data: CallData,
        result: Option<LocalId>,
        callee: FuncId,
        target: String,
        ret_ty: TypeId,
    }

    let mut work = Vec::new();
    for (function_id, function) in module.functions.iter() {
        for (block_id, block) in function.blocks.iter() {
            for &inst_id in &block.insts {
                let InstKind::Call { data, .. } = &function.insts[inst_id].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let name = module.name(module.functions[callee].name).to_string();
                let Some(rest) = name.strip_prefix("llvm.x86.avx512.mask3.vfmsubadd.") else {
                    continue;
                };
                let Some((kind, width)) = rest.split_once('.') else {
                    continue;
                };
                if width != "512" || data.args.len() != 5 {
                    continue;
                }
                let target = format!("llvm.x86.avx512.vfmaddsub.{kind}.512");
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    data: (**data).clone(),
                    result: function.inst_result(inst_id),
                    callee,
                    target,
                    ret_ty: data.ret_ty,
                });
            }
        }
    }

    let i1_ty = module.types.int(1);
    let i32_ty = module.types.int(32);
    for item in work {
        let Some(old_result) = item.result else {
            continue;
        };
        let Some((_, len, scalable)) = module.types.vector_info(item.ret_ty) else {
            continue;
        };
        let mask_vec_ty = module.types.vector(i1_ty, len, scalable);
        let symbol = module.intern(&item.target);
        let target = module.function_or_insert(symbol);
        let target_ty = module.types.function(
            item.ret_ty,
            vec![item.ret_ty, item.ret_ty, item.ret_ty, i32_ty],
            false,
        );
        {
            let signature: Vec<(Option<Symbol>, TypeId)> = vec![
                (None, item.ret_ty),
                (None, item.ret_ty),
                (None, item.ret_ty),
                (None, i32_ty),
            ];
            let declaration = &mut module.functions[target];
            declaration.is_declaration = true;
            declaration.is_placeholder = false;
            declaration.replace_signature(target_ty, &signature);
        }
        let function = &mut module.functions[item.function];
        let original_len = function.blocks[item.block].insts.len();
        let fneg = function.add_inst(
            item.block,
            Instruction::new(InstKind::FNeg {
                flags: item.data.fastmath,
                value: item.data.args[2],
            }),
        );
        let neg = function.add_local(None, item.ret_ty, fneg);
        function.set_inst_result(fneg, Some(neg));
        let mut call = item.data.clone();
        call.callee = Operand::function(target_ty, target);
        call.fn_ty = target_ty;
        call.args = vec![
            item.data.args[0],
            item.data.args[1],
            Operand::local(item.ret_ty, neg),
            item.data.args[4],
        ];
        call.arg_attrs = vec![Arc::new(Vec::new()); call.args.len()];
        call.attrs = Arc::new(Vec::new());
        call.ret_attrs = Arc::new(Vec::new());
        let call_inst = function.add_inst(
            item.block,
            Instruction::new(InstKind::Call {
                tail: TailKind::None,
                data: Box::new(call),
            }),
        );
        let product = function.add_local(None, item.ret_ty, call_inst);
        function.set_inst_result(call_inst, Some(product));
        let mask = function.add_inst(
            item.block,
            Instruction::new(InstKind::Cast {
                op: CastOp::BitCast,
                value: item.data.args[3],
                to: mask_vec_ty,
                flags: 0,
            }),
        );
        let mask_local = function.add_local(None, mask_vec_ty, mask);
        function.set_inst_result(mask, Some(mask_local));
        let select = function.add_inst(
            item.block,
            Instruction::new(InstKind::Select {
                cond: Operand::local(mask_vec_ty, mask_local),
                on_true: Operand::local(item.ret_ty, product),
                on_false: item.data.args[2],
                fastmath: item.data.fastmath,
            }),
        );
        function.set_inst_result(select, Some(old_result));
        function.define_local(old_result, item.ret_ty, select);
        function.set_local_name(old_result, None);
        function.defer_inst_replacement(
            item.block,
            original_len,
            item.inst,
            &[fneg, call_inst, mask, select],
        );
        function.set_inst_result(item.inst, None);
        module.retire_function(item.callee);
    }
    module.flush_inst_replacements();
}
/// Renames old declarations. One whose new name the module declares already
/// gives its calls to that declaration.
fn rename_declarations(module: &mut Module, renames: Vec<(FuncId, String)>) {
    let mut merges = Vec::new();
    for (id, name) in renames {
        let symbol = module.intern(&name);
        match module.function_named(symbol) {
            None => module.rename_function(id, symbol),
            Some(existing) if module.functions[existing].ty == module.functions[id].ty => {
                merges.push((id, existing));
            }
            Some(_) => {}
        }
    }
    module.merge_functions(&merges);
}

fn upgrade_experimental_names(module: &mut Module) {
    const RENAMES: &[(&str, &str)] = &[
        ("llvm.experimental.stepvector.", "llvm.stepvector."),
        (
            "llvm.experimental.vector.partial.reduce.add.",
            "llvm.vector.partial.reduce.add.",
        ),
        ("llvm.experimental.vector.reverse.", "llvm.vector.reverse."),
        (
            "llvm.invariant.group.barrier",
            "llvm.launder.invariant.group.p0",
        ),
    ];
    let mut renames = Vec::new();
    for (id, function) in module.functions.iter() {
        let name = module.name(function.name);
        for (old, new) in RENAMES {
            if let Some(suffix) = name.strip_prefix(old) {
                let renamed = if *old == "llvm.invariant.group.barrier" {
                    (*new).to_string()
                } else {
                    format!("{new}{suffix}")
                };
                renames.push((id, renamed));
                break;
            }
        }
    }
    rename_declarations(module, renames);
}

/// The intrinsic `name` belongs to when it is `base` or `base` with overload
/// suffixes; none of the bases below is a prefix of another intrinsic.
fn is_intrinsic_named(name: &str, base: &str) -> bool {
    name.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// UpgradeIntrinsicFunction's legacy AMDGPU wmma cases: the iu8 forms without
/// the clamp operand gain `i1 false`, and six float forms with matrix A and B
/// modifiers lose them. No other wmma or swmmac intrinsic is upgraded.
fn upgrade_amdgpu_wmma(module: &mut Module) {
    const WITHOUT_CLAMP: [(&str, usize); 2] = [
        ("llvm.amdgcn.wmma.i32.16x16x64.iu8", 7),
        ("llvm.amdgcn.swmmac.i32.16x16x128.iu8", 8),
    ];
    const WITH_MODIFIERS: [&str; 6] = [
        "llvm.amdgcn.wmma.f32.16x16x4.f32",
        "llvm.amdgcn.wmma.f32.16x16x32.bf16",
        "llvm.amdgcn.wmma.f32.16x16x32.f16",
        "llvm.amdgcn.wmma.f16.16x16x32.f16",
        "llvm.amdgcn.wmma.bf16.16x16x32.bf16",
        "llvm.amdgcn.wmma.bf16f32.16x16x32.bf16",
    ];
    if !module.functions.iter().any(|(_, function)| {
        let name = module.name(function.name);
        name.starts_with("llvm.amdgcn.wmma.") || name.starts_with("llvm.amdgcn.swmmac.")
    }) {
        return;
    }
    let i1_ty = module.types.int(1);
    let false_value = module.const_int(i1_ty, 0);
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let call_sites = call_sites_by_callee(module);
    for id in ids {
        let name = module.name(module.functions[id].name).to_string();
        if !name.starts_with("llvm.amdgcn.wmma.") && !name.starts_with("llvm.amdgcn.swmmac.") {
            continue;
        }
        // A function only referenced, as by a personality, has no type yet.
        let ty = module.functions[id].ty;
        if !module.types.is_valid(ty) {
            continue;
        }
        let Type::Function { ret, params, .. } = module.types.get(ty).clone() else {
            continue;
        };
        let adds_clamp = WITHOUT_CLAMP
            .iter()
            .any(|&(base, count)| is_intrinsic_named(&name, base) && params.len() == count);
        let drops_modifiers = !adds_clamp
            && params.len() == 8
            && WITH_MODIFIERS
                .iter()
                .any(|base| is_intrinsic_named(&name, base));
        let new_params = if adds_clamp {
            let mut params = params.clone();
            params.push(i1_ty);
            params
        } else if drops_modifiers {
            vec![
                params[1], params[3], params[4], params[5], params[6], params[7],
            ]
        } else {
            continue;
        };
        let new_ty = module.types.function(ret, new_params.clone(), false);
        let signature: Vec<(Option<Symbol>, TypeId)> =
            new_params.iter().map(|ty| (None, *ty)).collect();
        module.functions[id].replace_signature(new_ty, &signature);
        if let Some(sites) = call_sites.get(&id) {
            for &(fid, inst) in sites {
                let InstKind::Call { data, .. } = &mut module.functions[fid].insts[inst].kind
                else {
                    continue;
                };
                if adds_clamp {
                    data.args.push(Operand::constant(i1_ty, false_value));
                } else if data.args.len() == 8 {
                    data.args.remove(2);
                    data.args.remove(0);
                }
                data.fn_ty = new_ty;
            }
        }
    }
}
fn upgrade_amdgpu_atomics(module: &mut Module) -> Result<()> {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        ptr: Operand,
        value: Operand,
        ret_ty: TypeId,
        result: Option<LocalId>,
        op: AtomicRmwOp,
        ordering: AtomicOrdering,
        volatile: bool,
        bf16: bool,
        addrspace: u32,
    }

    fn op_for(name: &str) -> Option<AtomicRmwOp> {
        if name.starts_with("ds.fadd")
            || name.starts_with("global.atomic.fadd")
            || name.starts_with("flat.atomic.fadd")
        {
            Some(AtomicRmwOp::FAdd)
        } else if name.contains(".fmin.num") || name.contains(".fmax.num") {
            // C++ still has these.
            None
        } else if name.starts_with("ds.fmin")
            || name.starts_with("global.atomic.fmin")
            || name.starts_with("flat.atomic.fmin")
        {
            Some(AtomicRmwOp::FMin)
        } else if name.starts_with("ds.fmax")
            || name.starts_with("global.atomic.fmax")
            || name.starts_with("flat.atomic.fmax")
        {
            Some(AtomicRmwOp::FMax)
        } else if name.starts_with("atomic.inc.") {
            Some(AtomicRmwOp::UIncWrap)
        } else if name.starts_with("atomic.dec.") {
            Some(AtomicRmwOp::UDecWrap)
        } else if name.starts_with("atomic.cond.sub") {
            Some(AtomicRmwOp::USubCond)
        } else if name.starts_with("atomic.csub") {
            Some(AtomicRmwOp::USubSat)
        } else {
            None
        }
    }

    let mut work = Vec::new();
    let mut dropped = Vec::new();
    let mut callees = FastHashSet::default();
    for (function_id, function) in module.functions.iter() {
        for (block_id, block) in function.blocks.iter() {
            for &inst_id in &block.insts {
                let InstKind::Call { data, .. } = &function.insts[inst_id].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let name = module.name(module.functions[callee].name);
                let Some(rest) = name.strip_prefix("llvm.amdgcn.") else {
                    continue;
                };
                let Some(op) = op_for(rest) else {
                    continue;
                };
                callees.insert(callee);
                let result = function.inst_result(inst_id);
                if data.args.len() < 2 {
                    dropped.push((function_id, block_id, inst_id));
                    continue;
                }
                let ptr = data.args[0];
                let value = data.args[1];
                let Type::Pointer(addrspace) = module.types.get(ptr.ty) else {
                    dropped.push((function_id, block_id, inst_id));
                    continue;
                };
                let addrspace = *addrspace;
                if value.ty != data.ret_ty {
                    dropped.push((function_id, block_id, inst_id));
                    continue;
                }
                let mut ordering = AtomicOrdering::SequentiallyConsistent;
                if let Some(arg) = data.args.get(2)
                    && let OperandKind::Const(id) = arg.kind()
                    && let ConstKind::Int(bits) = module.constant(id).kind
                {
                    ordering = match bits {
                        2 => AtomicOrdering::Monotonic,
                        4 => AtomicOrdering::Acquire,
                        5 => AtomicOrdering::Release,
                        6 => AtomicOrdering::AcquireRelease,
                        7 => AtomicOrdering::SequentiallyConsistent,
                        _ => AtomicOrdering::SequentiallyConsistent,
                    };
                }
                let volatile = match data.args.get(4) {
                    Some(arg) => match arg.kind() {
                        OperandKind::Const(id) => {
                            !matches!(module.constant(id).kind, ConstKind::Int(0))
                        }
                        _ => true,
                    },
                    None => false,
                };
                let bf16 = module
                    .types
                    .vector_info(data.ret_ty)
                    .is_some_and(|(elem, _, _)| matches!(module.types.get(elem), Type::Int(16)));
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    ptr,
                    value,
                    ret_ty: data.ret_ty,
                    result,
                    op,
                    ordering,
                    volatile,
                    bf16,
                    addrspace,
                });
            }
        }
    }

    let mut dropped_by_block: FastHashMap<(FuncId, BlockId), FastHashSet<crate::inst::InstId>> =
        FastHashMap::default();
    for (function, block, inst) in dropped {
        if let Some(local) = module.functions[function].inst_result(inst) {
            module.functions[function].set_local_name(local, None);
        }
        dropped_by_block
            .entry((function, block))
            .or_default()
            .insert(inst);
    }
    for ((function, block), insts) in dropped_by_block {
        module.functions[function].blocks[block]
            .insts
            .retain(|inst| !insts.contains(inst));
        for inst in insts {
            module.functions[function].set_inst_result(inst, None);
            module.functions[function].inst_metadata.clear(inst);
        }
    }

    if work.is_empty() {
        return Ok(());
    }

    let i32_ty = module.types.int(32);
    let empty_id = module.add_metadata(Metadata::Node {
        distinct: false,
        operands: Vec::new(),
    });
    let private = module.const_int(i32_ty, 5);
    let private_next = module.const_int(i32_ty, 6);
    let private = MetadataOperand::Inline(module.add_metadata_value(i32_ty, private));
    let private_next = MetadataOperand::Inline(module.add_metadata_value(i32_ty, private_next));
    let range_id = module.add_metadata(Metadata::Node {
        distinct: false,
        operands: vec![private, private_next],
    });
    let agent = module
        .intern_sync_scope("agent")
        .map(SyncScope::Custom)
        .ok_or_else(|| {
            Error::parse(format!(
                "the AMDGPU atomic upgrade needs {}",
                crate::nvvm::TOO_MANY_SCOPES
            ))
        })?;

    for item in work {
        let size = module.type_store_size(item.value.ty).max(1);
        let align = alignment(Some(size));
        let mut attachments = Vec::new();
        if item.addrspace == 0 {
            attachments.push(MetadataAttachment {
                kind: "noalias.addrspace".to_string(),
                node: range_id,
            });
        }
        if item.addrspace != 3 {
            attachments.push(MetadataAttachment {
                kind: "amdgpu.no.fine.grained.memory".to_string(),
                node: empty_id,
            });
            if item.op == AtomicRmwOp::FAdd
                && matches!(module.types.get(item.ret_ty), Type::Float(FloatKind::Float))
            {
                attachments.push(MetadataAttachment {
                    kind: "amdgpu.ignore.denormal.mode".to_string(),
                    node: empty_id,
                });
            }
        }

        if !item.bf16 {
            let function = &mut module.functions[item.function];
            function.insts[item.inst].kind = InstKind::AtomicRmw {
                op: item.op,
                elementwise: false,
                ptr: item.ptr,
                value: item.value,
                align,
                volatile: item.volatile,
                ordering: item.ordering,
                syncscope: agent,
            };
            function.inst_metadata.set_metadata(item.inst, attachments);
            if let Some(local) = item.result {
                function.set_local_name(local, None);
            }
            continue;
        }

        let (elem, len, scalable) = module.types.vector_info(item.ret_ty).unwrap();
        let _ = elem;
        let bf16_elem = module.types.float(FloatKind::BFloat);
        let bf16_ty = module.types.vector(bf16_elem, len, scalable);
        let function = &mut module.functions[item.function];
        let original_len = function.blocks[item.block].insts.len();
        let cast_in = function.add_inst(
            item.block,
            Instruction::new(InstKind::Cast {
                op: CastOp::BitCast,
                value: item.value,
                to: bf16_ty,
                flags: 0,
            }),
        );
        let cast_in_local = function.add_local(None, bf16_ty, cast_in);
        function.set_inst_result(cast_in, Some(cast_in_local));
        let rmw = function.add_inst(
            item.block,
            Instruction::new(InstKind::AtomicRmw {
                op: item.op,
                elementwise: false,
                ptr: item.ptr,
                value: Operand::local(bf16_ty, cast_in_local),
                align,
                volatile: item.volatile,
                ordering: item.ordering,
                syncscope: agent,
            }),
        );
        function.inst_metadata.set_metadata(rmw, attachments);
        let rmw_local = function.add_local(None, bf16_ty, rmw);
        function.set_inst_result(rmw, Some(rmw_local));
        let cast_out = function.add_inst(
            item.block,
            Instruction::new(InstKind::Cast {
                op: CastOp::BitCast,
                value: Operand::local(bf16_ty, rmw_local),
                to: item.ret_ty,
                flags: 0,
            }),
        );
        let out_local = match item.result {
            Some(local) => {
                function.set_local_name(local, None);
                function.define_local(local, item.ret_ty, cast_out);
                local
            }
            None => function.add_local(None, item.ret_ty, cast_out),
        };
        function.set_inst_result(cast_out, Some(out_local));
        function.defer_inst_replacement(
            item.block,
            original_len,
            item.inst,
            &[cast_in, rmw, cast_out],
        );
        function.set_inst_result(item.inst, None);
        function.inst_metadata.clear(item.inst);
    }

    module.flush_inst_replacements();
    let mut still_used: FastHashSet<FuncId> = FastHashSet::default();
    for function in module.functions.values() {
        for block in function.blocks.values() {
            for &inst in &block.insts {
                if let InstKind::Call { data, .. } = &function.insts[inst].kind
                    && let OperandKind::Function(callee) = data.callee.kind()
                    && callees.contains(&callee)
                {
                    still_used.insert(callee);
                }
            }
        }
    }
    let mut callees: Vec<FuncId> = callees.into_iter().collect();
    callees.sort_unstable();
    for callee in callees {
        if !still_used.contains(&callee) {
            module.retire_function(callee);
        }
    }
    Ok(())
}

/// The arguments of `llvm.x86.sse41.ptest*` were `<4 x float>` and are
/// `<2 x i64>` now: `upgradePTESTIntrinsic`, and a bitcast per argument of each
/// call whose first argument has the old type.
fn upgrade_ptest_intrinsics(module: &mut Module) {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        args: Vec<Operand>,
        callee: FuncId,
    }

    let float_ty = module.types.float(FloatKind::Float);
    let old_ty = module.types.vector(float_ty, 4, false);
    let i64_ty = module.types.int(64);
    let ptest_ty = module.types.vector(i64_ty, 2, false);
    let mut upgraded: FastHashSet<FuncId> = FastHashSet::default();
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in ids {
        let function = &module.functions[id];
        if !module
            .name(function.name)
            .strip_prefix("llvm.x86.sse41.ptest")
            .is_some_and(|test| matches!(test, "c" | "z" | "nzc"))
            || !module.types.is_valid(function.ty)
        {
            continue;
        }
        let Type::Function { ret, params, .. } = module.types.get(function.ty) else {
            continue;
        };
        if params.len() != 2 || params[0] != old_ty {
            continue;
        }
        let new_ty = module.types.function(*ret, vec![ptest_ty, ptest_ty], false);
        module.functions[id].replace_signature(new_ty, &[(None, ptest_ty), (None, ptest_ty)]);
        upgraded.insert(id);
    }
    if upgraded.is_empty() {
        return;
    }

    let mut work = Vec::new();
    for (function_id, function) in module.functions.iter() {
        for (block_id, block) in function.blocks.iter() {
            for &inst_id in &block.insts {
                let InstKind::Call { data, .. } = &function.insts[inst_id].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                if !upgraded.contains(&callee)
                    || !matches!(&data.args[..], [first, _] if first.ty == old_ty)
                {
                    continue;
                }
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    args: data.args.clone(),
                    callee,
                });
            }
        }
    }

    // Names are unique per function, as ValueSymbolTable makes them.
    let mut names: Option<(FuncId, FastHashSet<Symbol>, u32)> = None;
    for item in work {
        if names.as_ref().is_none_or(|(id, ..)| *id != item.function) {
            let function = &module.functions[item.function];
            let taken = (0..function.locals.len())
                .filter_map(|local| function.local_name(local as LocalId))
                .chain(function.blocks.iter().filter_map(|(_, block)| block.name()))
                .collect();
            names = Some((item.function, taken, 0));
        }
        let mut symbols = Vec::with_capacity(item.args.len());
        let mut values = Vec::with_capacity(item.args.len());
        for arg in item.args {
            if arg.ty == ptest_ty {
                values.push(arg);
                symbols.push(None);
                continue;
            }
            if let OperandKind::Const(value) = arg.kind() {
                let value = module.add_constant(Constant::new(
                    ptest_ty,
                    ConstKind::Expr(ConstExpr::Cast {
                        op: CastOp::BitCast,
                        value: Operand::constant(arg.ty, value),
                    }),
                ));
                values.push(Operand::constant(ptest_ty, value));
                symbols.push(None);
                continue;
            }
            values.push(arg);
            let Some((_, taken, last)) = &mut names else {
                continue;
            };
            let mut name = module.intern("cast");
            while !taken.insert(name) {
                *last += 1;
                name = module.intern(&format!("cast{last}"));
            }
            symbols.push(Some(name));
        }
        let new_fn_ty = module.functions[item.callee].ty;
        let function = &mut module.functions[item.function];
        let original_len = function.blocks[item.block].insts.len();
        let mut casts = Vec::new();
        let mut args = Vec::with_capacity(2);
        for (arg, symbol) in values.into_iter().zip(symbols) {
            if symbol.is_none() {
                args.push(arg);
                continue;
            }
            let cast = function.add_inst(
                item.block,
                Instruction::new(InstKind::Cast {
                    op: CastOp::BitCast,
                    value: arg,
                    to: ptest_ty,
                    flags: 0,
                }),
            );
            let local = function.add_local(symbol, ptest_ty, cast);
            function.set_inst_result(cast, Some(local));
            casts.push(cast);
            args.push(Operand::local(ptest_ty, local));
        }
        let function = &mut module.functions[item.function];
        if let InstKind::Call { data, tail } = &mut function.insts[item.inst].kind {
            // C++ makes a new call, which has the place in the source alone.
            *tail = TailKind::None;
            **data = CallData {
                ret_ty: data.ret_ty,
                fn_ty: new_fn_ty,
                callee: data.callee,
                arg_attrs: vec![empty_attributes(); args.len()],
                args,
                fastmath: Default::default(),
                calling_conv: 0,
                operand_bundles: Vec::new(),
                ret_attrs: empty_attributes(),
                attrs: empty_attributes(),
                attr_group: None,
            };
            function
                .inst_metadata
                .set_metadata_other_than_dbg(item.inst, Vec::new());
        }
        let mut replacement = Vec::with_capacity(casts.len() + 1);
        replacement.extend_from_slice(&casts);
        replacement.push(item.inst);
        function.defer_inst_replacement(item.block, original_len, item.inst, &replacement);
    }
    module.flush_inst_replacements();
}

/// `llvm.convert.to.fp16` becomes `fptrunc` to `half` and a bitcast to the
/// call's type; `llvm.convert.from.fp16` a bitcast to `half` and `fpext`.
///
/// As in C++ `upgradeIntrinsicFunction1`, only a function with one parameter
/// whose two casts are valid (`convertIntrinsicValidType`) is upgraded; any
/// other keeps its declaration and its calls. Each call is then cast as
/// `upgradeConvertIntrinsicCall` does, from its own argument to its own type.
/// A call without an argument, or whose cast is not valid, rejects the
/// module (divergence D-0010).
fn upgrade_convert_fp16_intrinsics(module: &mut Module) -> Result<()> {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        value: Operand,
        casts: Vec<(CastOp, TypeId)>,
        result: Option<LocalId>,
    }

    let half_ty = module.types.float(FloatKind::Half);
    // Function id to its two casts through `half`.
    let mut upgraded: FastHashMap<FuncId, (CastOp, CastOp)> = FastHashMap::default();
    for (id, function) in module.functions.iter() {
        let name = module.name(function.name);
        let ops = if name.starts_with("llvm.convert.to.fp16") {
            (CastOp::FPTrunc, CastOp::BitCast)
        } else if name.starts_with("llvm.convert.from.fp16") {
            (CastOp::BitCast, CastOp::FPExt)
        } else {
            continue;
        };
        if !module.types.is_valid(function.ty) {
            continue;
        }
        let Type::Function { ret, params, .. } = module.types.get(function.ty) else {
            continue;
        };
        let &[param] = params.as_slice() else {
            continue;
        };
        if crate::verify::cast_is_valid(module, ops.0, param, half_ty)
            && crate::verify::cast_is_valid(module, ops.1, half_ty, *ret)
        {
            upgraded.insert(id, ops);
        }
    }
    if upgraded.is_empty() {
        return Ok(());
    }

    let mut work = Vec::new();
    for (function_id, function) in module.functions.iter() {
        for (block_id, block) in function.blocks.iter() {
            for &inst_id in &block.insts {
                let InstKind::Call { data, .. } = &function.insts[inst_id].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let Some(&(first, second)) = upgraded.get(&callee) else {
                    continue;
                };
                let name = module.name(module.functions[callee].name);
                // C++ reads the argument anyway and fails the assertion
                // `Out of bounds!` in getArgOperand.
                let Some(&value) = data.args.first() else {
                    return Err(crate::nvvm::missing_argument(name, 0));
                };
                let mut casts = Vec::with_capacity(2);
                let mut from = value.ty;
                for (op, to) in [(first, half_ty), (second, data.ret_ty)] {
                    // IRBuilder::CreateCast returns its operand when the
                    // types already match.
                    if from == to {
                        continue;
                    }
                    // CastInst::Create fails the assertion `Invalid cast!`
                    // (for a constant, `Invalid constantexpr cast!`), as for
                    // a void call.
                    if !crate::verify::cast_is_valid(module, op, from, to) {
                        return Err(crate::nvvm::upgrade_error(
                            name,
                            &format!(
                                "upgrades to an invalid cast from '{}' to '{}'",
                                module.types.display_bounded(from, 512),
                                module.types.display_bounded(to, 512)
                            ),
                        ));
                    }
                    casts.push((op, to));
                    from = to;
                }
                if casts.is_empty() {
                    // Both casts fold away, and C++ replaces the call's uses
                    // with its argument. Not ported: the uses may be in
                    // metadata. One identity bitcast keeps the module valid.
                    casts.push((CastOp::BitCast, data.ret_ty));
                }
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    value,
                    casts,
                    result: function.inst_result(inst_id),
                });
            }
        }
    }

    // Each call becomes its casts, in its place.
    for item in work {
        let Some(old_result) = item.result else {
            continue;
        };
        let function = &mut module.functions[item.function];
        let original_len = function.blocks[item.block].insts.len();
        let mut value = item.value;
        let mut new_insts = Vec::with_capacity(item.casts.len());
        for (index, &(op, to)) in item.casts.iter().enumerate() {
            let cast = function.add_inst(
                item.block,
                Instruction::new(InstKind::Cast {
                    op,
                    value,
                    to,
                    flags: 0,
                }),
            );
            // The last cast takes over the call's result, so its uses stay.
            let local = if index + 1 == item.casts.len() {
                function.define_local(old_result, to, cast);
                old_result
            } else {
                function.add_local(None, to, cast)
            };
            function.set_inst_result(cast, Some(local));
            value = Operand::local(to, local);
            new_insts.push(cast);
        }
        function.set_local_name(old_result, None);
        function.set_inst_result(item.inst, None);
        function.defer_inst_replacement(item.block, original_len, item.inst, &new_insts);
    }
    module.flush_inst_replacements();

    let ids: Vec<FuncId> = module
        .functions
        .iter()
        .map(|(id, _)| id)
        .filter(|id| upgraded.contains_key(id))
        .collect();
    for id in ids {
        module.retire_function(id);
    }
    Ok(())
}

fn upgrade_target_names(module: &mut Module) {
    struct TargetRename {
        old: FuncId,
        new: FuncId,
        fn_ty: TypeId,
        add_false: bool,
        param_count: u32,
    }

    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let i1_ty = module.types.int(1);
    let mut renames = Vec::new();
    for id in ids {
        if !module.functions[id].is_declaration && !module.functions[id].is_placeholder {
            continue;
        }
        let name = module.name(module.functions[id].name).to_string();
        let (target, add_false) = if name == "llvm.amdgcn.alignbit" {
            if module.functions[id].param_count() == 0 {
                continue;
            }
            let first = module.functions[id].local_type(0);
            (
                format!("llvm.fshr.{}", mangle_type(&module.types, first)),
                false,
            )
        } else if let Some(suffix) = name.strip_prefix("llvm.amdgcn.ldexp.") {
            (format!("llvm.ldexp.{suffix}.i32"), false)
        } else if let Some(suffix) = name.strip_prefix("llvm.arm.neon.vclz.") {
            (format!("llvm.ctlz.{suffix}"), true)
        } else if let Some(suffix) = name.strip_prefix("llvm.arm.neon.vcnt.") {
            (format!("llvm.ctpop.{suffix}"), false)
        } else if (name.starts_with("llvm.aarch64.neon.ld")
            || name.starts_with("llvm.aarch64.neon.st"))
            && name.ends_with(".p0i8")
        {
            (name.trim_end_matches("i8").to_string(), false)
        } else if let Some(suffix) = name.strip_prefix("llvm.wasm.laneselect.") {
            (format!("llvm.wasm.relaxed.laneselect.{suffix}"), false)
        } else if let Some(suffix) = name.strip_prefix("llvm.wasm.dot.") {
            (format!("llvm.wasm.relaxed.dot.{suffix}"), false)
        } else if let Some(suffix) = name.strip_prefix("llvm.wasm.fma.") {
            (format!("llvm.wasm.relaxed.madd.{suffix}"), false)
        } else if let Some(suffix) = name.strip_prefix("llvm.wasm.fms.") {
            (format!("llvm.wasm.relaxed.nmadd.{suffix}"), false)
        } else if matches!(
            name.as_str(),
            "llvm.aarch64.thread.pointer" | "llvm.arm.thread.pointer"
        ) && let Type::Function { ret, .. } = module.types.get(module.functions[id].ty)
        {
            (
                format!("llvm.thread.pointer.{}", mangle_type(&module.types, *ret)),
                false,
            )
        } else {
            continue;
        };
        let Type::Function {
            ret,
            params,
            varargs,
        } = module.types.get(module.functions[id].ty).clone()
        else {
            continue;
        };
        let mut params = params;
        if add_false {
            params.push(i1_ty);
        }
        let fn_ty = module.types.function(ret, params.clone(), varargs);
        let symbol = module.intern(&target);
        let new_id = match module.function_named(symbol) {
            Some(existing) if existing != id => existing,
            _ => {
                module.rename_function(id, symbol);
                id
            }
        };
        if new_id != id {
            let declaration = &mut module.functions[new_id];
            declaration.is_declaration = true;
            declaration.is_placeholder = false;
            if declaration.ty != fn_ty {
                let signature: Vec<(Option<Symbol>, TypeId)> =
                    params.iter().map(|ty| (None, *ty)).collect();
                declaration.replace_signature(fn_ty, &signature);
            }
        } else if module.functions[id].ty != fn_ty {
            let signature: Vec<(Option<Symbol>, TypeId)> =
                params.iter().map(|ty| (None, *ty)).collect();
            module.functions[id].replace_signature(fn_ty, &signature);
        }
        renames.push(TargetRename {
            old: id,
            new: new_id,
            fn_ty,
            add_false,
            param_count: params.len() as u32,
        });
    }
    if renames.is_empty() {
        return;
    }
    let rename_index: FastHashMap<FuncId, usize> = renames
        .iter()
        .enumerate()
        .map(|(index, rename)| (rename.old, index))
        .collect();

    let false_value = Operand::constant(i1_ty, module.const_int(i1_ty, 0));
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for fid in function_ids {
        if module.functions[fid].is_declaration {
            continue;
        }
        let blocks: Vec<BlockId> = module.functions[fid]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        for block in blocks {
            let insts = module.functions[fid].blocks[block].insts.clone();
            for inst in insts {
                let InstKind::Call { data, .. } = &mut module.functions[fid].insts[inst].kind
                else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let Some(&rename_index) = rename_index.get(&callee) else {
                    continue;
                };
                let rename = &renames[rename_index];
                if rename.add_false && data.args.len() + 1 == rename.param_count as usize {
                    data.args.push(false_value);
                    data.arg_attrs.push(empty_attributes());
                }
                data.fn_ty = rename.fn_ty;
                data.callee = Operand::function(rename.fn_ty, rename.new);
            }
        }
    }
    for rename in renames {
        if rename.new != rename.old {
            module.retire_function(rename.old);
            module.record_replacement(rename.old, rename.new, None);
        }
    }
}

fn metadata_int(module: &mut Module, ty: TypeId, value: u128) -> MetadataId {
    let constant = module.const_int(ty, value);
    module.add_metadata_value(ty, constant)
}

fn metadata_integer(module: &Module, id: MetadataId) -> Option<u128> {
    let Metadata::Value { value, .. } = module.metadata(id) else {
        return None;
    };
    match module.constant(*value).kind {
        crate::constant::ConstKind::Int(bits) => Some(bits),
        _ => None,
    }
}

fn metadata_text(module: &Module, id: MetadataId) -> Option<Vec<u8>> {
    let Metadata::String(text) = module.metadata(id) else {
        return None;
    };
    Some(text.to_vec())
}

fn metadata_operand_id(operand: &MetadataOperand) -> Option<MetadataId> {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
        MetadataOperand::Null => None,
    }
}

fn upgrade_module_flags(module: &mut Module) {
    let Some(index) = module
        .named_metadata
        .iter()
        .position(|(name, _)| module.name(*name) == "llvm.module.flags")
    else {
        return;
    };
    let i32_ty = module.types.int(32);
    let i8_ty = module.types.int(8);
    let arm_target = module
        .target_triple
        .as_deref()
        .is_some_and(|triple| triple.starts_with("aarch64") || triple.starts_with("arm"));
    let roots = module.named_metadata[index].1.clone();
    let mut has_objc = false;
    let mut has_class_properties = false;
    let mut swift = None;
    let mut appended = Vec::new();
    for root in roots {
        let operands = match module.metadata(root) {
            Metadata::Node { operands, .. } => operands,
            _ => continue,
        };
        if operands.len() != 3 {
            continue;
        }
        let Some(key_id) = metadata_operand_id(&operands[1]) else {
            continue;
        };
        let Some(key) = metadata_text(module, key_id) else {
            continue;
        };
        let behavior = metadata_operand_id(&operands[0])
            .and_then(|id| metadata_integer(module, id))
            .unwrap_or(0);
        let value_id = metadata_operand_id(&operands[2]);
        let mut new_operands = operands.clone();
        let original_operands = new_operands.clone();
        match key.as_slice() {
            b"Objective-C Image Info Version" => has_objc = true,
            b"Objective-C Class Properties" => has_class_properties = true,
            b"PIC Level" if behavior == 1 || behavior == 7 => {
                new_operands[0] = MetadataOperand::Inline(metadata_int(module, i32_ty, 8));
            }
            b"PIE Level" if behavior == 1 => {
                new_operands[0] = MetadataOperand::Inline(metadata_int(module, i32_ty, 7));
            }
            b"branch-target-enforcement"
            | b"sign-return-address"
            | b"sign-return-address-all"
            | b"sign-return-address-with-bkey"
                if behavior == 1 =>
            {
                new_operands[0] = MetadataOperand::Inline(metadata_int(module, i32_ty, 8));
                if arm_target
                    && value_id
                        .and_then(|id| metadata_integer(module, id))
                        .is_some_and(|value| value == 1)
                {
                    new_operands[2] = MetadataOperand::Inline(metadata_int(module, i32_ty, 2));
                }
            }
            b"Objective-C Image Info Section" => {
                if let Some(text) = value_id.and_then(|id| metadata_text(module, id)) {
                    let compact: Vec<u8> = text.into_iter().filter(|byte| *byte != b' ').collect();
                    if compact != key {
                        let symbol = module.add_metadata_string(compact);
                        new_operands[2] = MetadataOperand::Inline(symbol);
                    }
                }
            }
            b"Objective-C Garbage Collection" => {
                if let Some(id) = value_id
                    && let Metadata::Value { ty, value } = module.metadata(id)
                    && *ty != i8_ty
                    && let crate::constant::ConstKind::Int(bits) = module.constant(*value).kind
                {
                    if bits > 0xff {
                        swift = Some((
                            ((bits & 0xff00) >> 8) as u32,
                            ((bits & 0xff00_0000) >> 24) as u8,
                            ((bits & 0xff_0000) >> 16) as u8,
                        ));
                    }
                    new_operands[0] = MetadataOperand::Inline(metadata_int(module, i32_ty, 1));
                    let value = module.const_int(i8_ty, bits & 0xff);
                    new_operands[2] =
                        MetadataOperand::Inline(module.add_metadata_value(i8_ty, value));
                }
            }
            b"amdgpu_code_object_version" => {
                let symbol = module.add_metadata_string(b"amdhsa_code_object_version".to_vec());
                new_operands[1] = MetadataOperand::Inline(symbol);
            }
            _ => {}
        }
        if new_operands != original_operands
            && let Metadata::Node { operands, .. } = module.metadata.get_mut(root)
        {
            *operands = new_operands;
        }
    }
    if has_objc && !has_class_properties {
        appended.push(module_flag_node(
            module,
            4,
            "Objective-C Class Properties",
            i32_ty,
            0,
        ));
    }
    if let Some((abi, major, minor)) = swift {
        appended.push(module_flag_node(
            module,
            1,
            "Swift ABI Version",
            i32_ty,
            abi as u128,
        ));
        appended.push(module_flag_node(
            module,
            1,
            "Swift Major Version",
            i8_ty,
            major as u128,
        ));
        appended.push(module_flag_node(
            module,
            1,
            "Swift Minor Version",
            i8_ty,
            minor as u128,
        ));
    }
    module.named_metadata.roots_mut(index).extend(appended);
}

fn module_flag_node(
    module: &mut Module,
    behavior: u128,
    key: &str,
    value_ty: TypeId,
    value: u128,
) -> MetadataId {
    let i32_ty = module.types.int(32);
    let behavior = metadata_int(module, i32_ty, behavior);
    let key = module.add_metadata_string(key.as_bytes().to_vec());
    let value = metadata_int(module, value_ty, value);
    module.add_metadata(Metadata::Node {
        distinct: false,
        operands: vec![
            MetadataOperand::Inline(behavior),
            MetadataOperand::Inline(key),
            MetadataOperand::Inline(value),
        ],
    })
}

fn upgrade_tbaa_metadata(module: &mut Module) {
    let mut candidates = Vec::new();
    for (function_id, function) in module.functions.iter() {
        for inst_id in function.inst_metadata.ids() {
            for attachment in function.inst_metadata.metadata_other_than_dbg(inst_id) {
                if attachment.kind == "tbaa" {
                    candidates.push((function_id, inst_id, attachment.clone()));
                }
            }
        }
    }
    if candidates.is_empty() {
        return;
    }
    let i64_ty = module.types.int(64);
    let mut updates = Vec::new();
    let mut upgraded: FastHashMap<MetadataId, MetadataId> = FastHashMap::default();
    for (function_id, inst_id, attachment) in candidates {
        let old = attachment.node;
        if let Some(&new) = upgraded.get(&old) {
            updates.push((function_id, inst_id, attachment, new));
            continue;
        }
        let Metadata::Node { operands, .. } = module.metadata(old).clone() else {
            continue;
        };
        if operands.is_empty() {
            continue;
        }
        if matches!(operands[0], MetadataOperand::Node(_)) && operands.len() >= 3 {
            continue;
        }
        let new = if operands.len() == 3 {
            let scalar = module.add_metadata(Metadata::Node {
                distinct: false,
                operands: vec![operands[0].clone(), operands[1].clone()],
            });
            let zero = metadata_int(module, i64_ty, 0);
            module.add_metadata(Metadata::Node {
                distinct: false,
                operands: vec![
                    MetadataOperand::Node(scalar),
                    MetadataOperand::Node(scalar),
                    MetadataOperand::Inline(zero),
                    operands[2].clone(),
                ],
            })
        } else {
            let zero = metadata_int(module, i64_ty, 0);
            module.add_metadata(Metadata::Node {
                distinct: false,
                operands: vec![
                    MetadataOperand::Node(old),
                    MetadataOperand::Node(old),
                    MetadataOperand::Inline(zero),
                ],
            })
        };
        upgraded.insert(old, new);
        updates.push((function_id, inst_id, attachment, new));
    }
    for (function_id, inst_id, attachment, new) in updates {
        let inst_metadata = &mut module.functions[function_id].inst_metadata;
        let mut metadata = inst_metadata.metadata_other_than_dbg(inst_id).to_vec();
        for existing in &mut metadata {
            if existing.kind == attachment.kind && existing.node == attachment.node {
                existing.node = new;
            }
        }
        inst_metadata.set_metadata_other_than_dbg(inst_id, metadata);
    }
}

fn tbaa_node(module: &Module, id: MetadataId) -> Option<&[MetadataOperand]> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => Some(operands),
        _ => None,
    }
}

fn tbaa_operand_node(operand: &MetadataOperand) -> Option<MetadataId> {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
        MetadataOperand::Null => None,
    }
}

fn tbaa_int(module: &Module, operand: &MetadataOperand) -> Option<(u128, u32)> {
    let id = tbaa_operand_node(operand)?;
    let Metadata::Value { ty, value } = module.metadata(id) else {
        return None;
    };
    let Type::Int(width) = module.types.get(*ty) else {
        return None;
    };
    match module.constant(*value).kind {
        ConstKind::Int(value) => Some((value, *width)),
        _ => None,
    }
}

fn tbaa_root(module: &Module, id: MetadataId) -> bool {
    tbaa_node(module, id).is_some_and(|operands| operands.len() < 2)
}

#[derive(Default)]
struct TbaaCache {
    scalar: FastHashMap<MetadataId, bool>,
    acyclic: FastHashMap<MetadataId, bool>,
    base_width: FastHashMap<(MetadataId, bool), Option<u32>>,
    valid: FastHashMap<MetadataId, bool>,
}

fn tbaa_scalar(module: &Module, id: MetadataId, cache: &mut FastHashMap<MetadataId, bool>) -> bool {
    if let Some(&scalar) = cache.get(&id) {
        return scalar;
    }
    let mut path = Vec::new();
    let mut seen = FastHashSet::default();
    let mut current = Some(id);
    let scalar = loop {
        let Some(id) = current else {
            break false;
        };
        if let Some(&scalar) = cache.get(&id) {
            break scalar;
        }
        if !seen.insert(id) {
            break false;
        }
        path.push(id);
        let Some(operands) = tbaa_node(module, id) else {
            break false;
        };
        if operands.len() != 2 && operands.len() != 3 {
            break false;
        }
        if !matches!(
            tbaa_operand_node(&operands[0]).map(|id| module.metadata(id)),
            Some(Metadata::String(_))
        ) {
            break false;
        }
        if operands.len() == 3 && !matches!(tbaa_int(module, &operands[2]), Some((0, _))) {
            break false;
        }
        let Some(parent) = tbaa_operand_node(&operands[1]) else {
            break false;
        };
        if tbaa_root(module, parent) {
            break true;
        }
        current = Some(parent);
    };
    for id in path {
        cache.insert(id, scalar);
    }
    scalar
}

fn tbaa_new_format(module: &Module, id: MetadataId) -> bool {
    tbaa_node(module, id)
        .is_some_and(|operands| operands.len() >= 4 && tbaa_operand_node(&operands[0]).is_some())
}

fn tbaa_acyclic(
    module: &Module,
    id: MetadataId,
    cache: &mut FastHashMap<MetadataId, bool>,
) -> bool {
    if let Some(&acyclic) = cache.get(&id) {
        return acyclic;
    }
    let mut path = Vec::new();
    let mut seen = FastHashSet::default();
    let mut current = Some(id);
    let acyclic = loop {
        let Some(id) = current else {
            break true;
        };
        if let Some(&acyclic) = cache.get(&id) {
            break acyclic;
        }
        if !seen.insert(id) {
            break false;
        }
        path.push(id);
        let Some(operands) = tbaa_node(module, id) else {
            break false;
        };
        current = if tbaa_new_format(module, id) {
            tbaa_operand_node(&operands[0])
        } else if tbaa_root(module, id) {
            None
        } else {
            tbaa_operand_node(&operands[1])
        };
    };
    for id in path {
        cache.insert(id, acyclic);
    }
    acyclic
}

fn tbaa_base_width(
    module: &Module,
    id: MetadataId,
    new_format: bool,
    cache: &mut TbaaCache,
) -> Option<u32> {
    if let Some(&width) = cache.base_width.get(&(id, new_format)) {
        return width;
    }
    let width = (|| {
        let operands = tbaa_node(module, id)?;
        if operands.len() < 2 {
            return None;
        }
        if operands.len() == 2 {
            return tbaa_scalar(module, id, &mut cache.scalar).then_some(0);
        }
        if new_format {
            if operands.len() % 3 != 0 || tbaa_int(module, &operands[1]).is_none() {
                return None;
            }
        } else if operands.len() % 2 != 1 {
            return None;
        }
        if !new_format
            && !matches!(
                tbaa_operand_node(&operands[0]).map(|id| module.metadata(id)),
                Some(Metadata::String(_))
            )
        {
            return None;
        }
        let start = if new_format { 3 } else { 1 };
        let step = if new_format { 3 } else { 2 };
        let mut width = None;
        let mut previous = None;
        let mut index = start;
        while index < operands.len() {
            let field = tbaa_operand_node(&operands[index])?;
            tbaa_node(module, field)?;
            let (offset, offset_width) = tbaa_int(module, &operands[index + 1])?;
            let entry_width = *width.get_or_insert(offset_width);
            if entry_width != offset_width {
                return None;
            }
            if previous.is_some_and(|previous| previous > offset) {
                return None;
            }
            previous = Some(offset);
            if new_format && tbaa_int(module, &operands[index + 2]).is_none() {
                return None;
            }
            index += step;
        }
        width
    })();
    cache.base_width.insert((id, new_format), width);
    width
}

fn tbaa_field(
    module: &Module,
    id: MetadataId,
    offset: u128,
    new_format: bool,
) -> Option<(MetadataId, u128)> {
    let operands = tbaa_node(module, id)?;
    if operands.len() == 2 {
        return Some((tbaa_operand_node(&operands[1])?, offset));
    }
    let start = if new_format { 3 } else { 1 };
    let step = if new_format { 3 } else { 2 };
    let mut index = start;
    while index < operands.len() {
        let (field_offset, _) = tbaa_int(module, &operands[index + 1])?;
        if field_offset > offset {
            if index == start {
                return None;
            }
            let previous = index - step;
            let (previous_offset, _) = tbaa_int(module, &operands[previous + 1])?;
            return Some((
                tbaa_operand_node(&operands[previous])?,
                offset - previous_offset,
            ));
        }
        index += step;
    }
    let last = operands.len() - step;
    let (last_offset, _) = tbaa_int(module, &operands[last + 1])?;
    Some((tbaa_operand_node(&operands[last])?, offset - last_offset))
}

fn tbaa_valid(module: &Module, id: MetadataId, cache: &mut TbaaCache) -> bool {
    if let Some(&valid) = cache.valid.get(&id) {
        return valid;
    }
    let valid = (|| {
        let Some(operands) = tbaa_node(module, id) else {
            return false;
        };
        if operands.is_empty() {
            return false;
        }
        let struct_path = tbaa_operand_node(&operands[0])
            .is_some_and(|id| tbaa_node(module, id).is_some())
            && operands.len() >= 3;
        if !struct_path {
            return false;
        }
        let Some(base) = tbaa_operand_node(&operands[0]) else {
            return false;
        };
        let Some(access) = tbaa_operand_node(&operands[1]) else {
            return false;
        };
        let new_format = tbaa_new_format(module, access);
        if new_format {
            if operands.len() != 4 && operands.len() != 5 {
                return false;
            }
            if tbaa_int(module, &operands[3]).is_none() {
                return false;
            }
        } else if operands.len() >= 5 {
            return false;
        }
        let immutability = if new_format { 4 } else { 3 };
        if operands.len() == immutability + 1
            && !matches!(tbaa_int(module, &operands[immutability]), Some((0 | 1, _)))
        {
            return false;
        }
        if !new_format && !tbaa_scalar(module, access, &mut cache.scalar) {
            return false;
        }
        if new_format && !tbaa_acyclic(module, access, &mut cache.acyclic) {
            return false;
        }
        let Some((mut offset, offset_width)) = tbaa_int(module, &operands[2]) else {
            return false;
        };
        let mut current = base;
        let mut seen = false;
        let mut path = FastHashSet::default();
        while !tbaa_root(module, current) {
            if !path.insert(current) {
                return false;
            }
            let Some(width) = tbaa_base_width(module, current, new_format, cache) else {
                return false;
            };
            if current == access {
                seen = true;
            }
            if (tbaa_scalar(module, current, &mut cache.scalar) || current == access) && offset != 0
            {
                return false;
            }
            if width != offset_width
                && !(width == 0 && offset == 0)
                && !(new_format && width == u32::MAX)
            {
                return false;
            }
            if new_format && seen {
                break;
            }
            let Some((next, next_offset)) = tbaa_field(module, current, offset, new_format) else {
                return false;
            };
            current = next;
            offset = next_offset;
        }
        seen
    })();
    cache.valid.insert(id, valid);
    valid
}

fn strip_invalid_tbaa(module: &mut Module) {
    let mut invalid = false;
    let mut cache = TbaaCache::default();
    'outer: for (_, function) in module.functions.iter() {
        for inst_id in function.inst_metadata.ids() {
            for attachment in function.inst_metadata.metadata_other_than_dbg(inst_id) {
                if attachment.kind == "tbaa" && !tbaa_valid(module, attachment.node, &mut cache) {
                    invalid = true;
                    break 'outer;
                }
            }
        }
    }
    if !invalid {
        return;
    }
    for function in module.functions.values_mut() {
        let inst_metadata = &mut function.inst_metadata;
        for inst_id in inst_metadata.ids() {
            let attachments = inst_metadata.metadata_other_than_dbg(inst_id);
            if attachments
                .iter()
                .any(|attachment| attachment.kind == "tbaa")
            {
                let metadata: Vec<_> = attachments
                    .iter()
                    .filter(|attachment| attachment.kind != "tbaa")
                    .cloned()
                    .collect();
                inst_metadata.set_metadata_other_than_dbg(inst_id, metadata);
            }
        }
    }
}

fn upgrade_lifetime_intrinsics(module: &mut Module) {
    struct LifetimeCall {
        function: FuncId,
        inst: crate::inst::InstId,
        base: &'static str,
        ptr: Operand,
        ptr_ty: TypeId,
        addrspace: u32,
    }

    // An older upgrade made these by mistake. C++ deletes them and what
    // calls them.
    let invalid: FastHashSet<FuncId> = module
        .functions
        .iter()
        .filter(|(_, function)| {
            matches!(
                module.name(function.name),
                "llvm.lifetime.start.i64" | "llvm.lifetime.end.i64"
            ) && function.is_declaration
                && function.param_count() == 1
        })
        .map(|(id, _)| id)
        .collect();
    reconcile_lifetime_declarations(module, &invalid);

    let mut calls = Vec::new();
    let mut removed = Vec::new();
    let function_ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for function_id in function_ids {
        let function = &module.functions[function_id];
        if function.is_declaration {
            continue;
        }
        let mut known = FastHashMap::default();
        let block_ids: Vec<BlockId> = function.blocks_in_order().map(|(id, _)| id).collect();
        for block in block_ids {
            for &inst in &function.blocks[block].insts {
                let InstKind::Call { data, .. } = &function.insts[inst].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                if invalid.contains(&callee) {
                    removed.push((function_id, block, inst));
                    continue;
                }
                let name = module.name(module.functions[callee].name);
                let base = if name.starts_with("llvm.lifetime.start") {
                    "llvm.lifetime.start"
                } else if name.starts_with("llvm.lifetime.end") {
                    "llvm.lifetime.end"
                } else {
                    continue;
                };
                if data.args.len() != 2 {
                    continue;
                }
                let Some(ptr) = lifetime_base_pointer(module, function, data.args[1], &mut known)
                else {
                    removed.push((function_id, block, inst));
                    continue;
                };
                let Type::Pointer(addrspace) = module.types.get(ptr.ty) else {
                    removed.push((function_id, block, inst));
                    continue;
                };
                calls.push(LifetimeCall {
                    function: function_id,
                    inst,
                    base,
                    ptr,
                    ptr_ty: ptr.ty,
                    addrspace: *addrspace,
                });
            }
        }
    }

    let mut removed_by_block: FastHashMap<(FuncId, BlockId), FastHashSet<crate::inst::InstId>> =
        FastHashMap::default();
    for (function_id, block, inst) in removed {
        removed_by_block
            .entry((function_id, block))
            .or_default()
            .insert(inst);
    }
    for ((function_id, block), removed) in removed_by_block {
        module.functions[function_id].remove_insts(block, &removed);
    }
    for id in invalid {
        module.retire_function(id);
    }

    for call in calls {
        let name = format!("{}.p{}", call.base, call.addrspace);
        let symbol = module.intern(&name);
        let id = module.function_or_insert(symbol);
        let ret = module.types.void();
        let fn_ty = module.types.function(ret, vec![call.ptr_ty], false);
        let function = &mut module.functions[id];
        if function.is_placeholder || function.is_declaration {
            function.is_declaration = true;
            function.is_placeholder = false;
            if function.param_count() != 1 || function.ty != fn_ty {
                function.replace_signature(fn_ty, &[(None, call.ptr_ty)]);
            }
        }
        let function = &mut module.functions[call.function];
        let InstKind::Call { data, .. } = &mut function.insts[call.inst].kind else {
            continue;
        };
        data.fn_ty = fn_ty;
        data.callee = Operand::function(fn_ty, id);
        data.args = vec![call.ptr];
        data.arg_attrs = vec![empty_attributes()];
    }
}

fn reconcile_lifetime_declarations(module: &mut Module, invalid: &FastHashSet<FuncId>) {
    let declarations: Vec<(FuncId, String)> = module
        .functions
        .iter()
        .filter(|(id, function)| function.is_declaration && !invalid.contains(id))
        .filter_map(|(id, function)| {
            let name = module.name(function.name);
            (name.starts_with("llvm.lifetime.start") || name.starts_with("llvm.lifetime.end"))
                .then(|| (id, name.to_string()))
        })
        .collect();
    let mut merges = Vec::new();
    for (id, name) in declarations {
        let (base, suffix) = if let Some(suffix) = name.strip_prefix("llvm.lifetime.start") {
            ("llvm.lifetime.start", suffix)
        } else if let Some(suffix) = name.strip_prefix("llvm.lifetime.end") {
            ("llvm.lifetime.end", suffix)
        } else {
            continue;
        };
        let Type::Function { params, .. } = module.types.get(module.functions[id].ty) else {
            continue;
        };
        let ptr_param = match params.as_slice() {
            [param] => Some(*param),
            [_, param] => Some(*param),
            _ => None,
        };
        let Some(ptr_param) = ptr_param else {
            continue;
        };
        let Type::Pointer(addrspace) = module.types.get(ptr_param) else {
            continue;
        };
        let addrspace = *addrspace;
        let ptr_ty = module.types.pointer_in(addrspace);
        let ret = module.types.void();
        let fn_ty = module.types.function(ret, vec![ptr_ty], false);
        let target = format!("{base}.p{addrspace}");
        let symbol = module.intern(&target);
        let existing = module.function_named(symbol);
        if let Some(existing) = existing
            && existing != id
        {
            let function = &mut module.functions[existing];
            function.is_declaration = true;
            function.is_placeholder = false;
            if function.param_count() != 1 || function.ty != fn_ty {
                function.replace_signature(fn_ty, &[(None, ptr_ty)]);
            }
            {
                let source = &mut module.functions[id];
                if source.param_count() != 1 || source.ty != fn_ty {
                    source.replace_signature(fn_ty, &[(None, ptr_ty)]);
                }
            }
            merges.push((id, existing));
            continue;
        }
        let function = &mut module.functions[id];
        function.is_declaration = true;
        function.is_placeholder = false;
        if function.param_count() != 1 || function.ty != fn_ty {
            function.replace_signature(fn_ty, &[(None, ptr_ty)]);
        }
        if suffix != format!(".p{addrspace}") {
            module.rename_function(id, symbol);
        }
    }
    module.merge_functions(&merges);
}

/// The alloca that `operand` points into through casts and zero offsets.
/// `known` keeps the answer for every pointer walked in this function, as many
/// calls can share one chain.
fn lifetime_base_pointer(
    module: &Module,
    function: &Function,
    operand: Operand,
    known: &mut FastHashMap<LocalId, Option<Operand>>,
) -> Option<Operand> {
    let mut current = operand;
    let mut path = Vec::new();
    let base = loop {
        let OperandKind::Local(id) = current.kind() else {
            break None;
        };
        if let Some(&base) = known.get(&id) {
            break base;
        }
        let local = function.local(id);
        if local.is_param() {
            break None;
        }
        let Some(inst) = local.def() else {
            break None;
        };
        current = match &function.insts[inst].kind {
            InstKind::Cast {
                op: CastOp::BitCast | CastOp::AddrSpaceCast,
                value,
                ..
            } => *value,
            InstKind::Gep { ptr, indices, .. }
                if indices.iter().all(|index| zero_gep_index(module, index)) =>
            {
                *ptr
            }
            InstKind::Alloca { .. } => break Some(current),
            _ => break None,
        };
        // A cycle ends here: its members have no base.
        known.insert(id, None);
        path.push(id);
    };
    for id in path {
        known.insert(id, base);
    }
    base
}

fn zero_gep_index(module: &Module, index: &GepIndex) -> bool {
    let OperandKind::Const(id) = index.value.kind() else {
        return false;
    };
    match &module.constant(id).kind {
        ConstKind::Int(0) | ConstKind::ZeroInitializer => true,
        ConstKind::Aggregate(elements) => elements
            .iter()
            .all(|element| matches!(module.constant(*element).kind, ConstKind::Int(0))),
        _ => false,
    }
}

/// The attributes `UpgradeIntrinsicFunction` gives every declaration of a
/// known intrinsic whose signature is valid: the intrinsic's own. Whatever
/// the declaration was written with is gone before the verifier runs.
pub fn upgrade_intrinsic_declarations(module: &mut Module) {
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let mut lists: FastHashMap<(&'static str, bool), Arc<Vec<Attribute>>> = FastHashMap::default();
    let mut list = |text: &'static str, is_function: bool| {
        Arc::clone(
            lists
                .entry((text, is_function))
                .or_insert_with(|| into_attributes(intrinsic_attributes(text, is_function))),
        )
    };
    for id in ids {
        let function = &module.functions[id];
        // A placeholder has no type yet.
        if !module.types.is_valid(function.ty) {
            continue;
        }
        let Some(intrinsic) = Intrinsic::lookup(module.name(function.name)) else {
            continue;
        };
        if intrinsic
            .match_signature(&module.types, function.ty)
            .is_err()
        {
            continue;
        }
        let info = crate::intrinsics::attributes_of(intrinsic);
        // A range has the width of the type it is on (IntrinsicEmitter's
        // `ArgType->getScalarSizeInBits()`); the table has it for i32.
        let slot_type = |arg_no: u32| {
            let Type::Function { ret, params, .. } = module.types.get(function.ty) else {
                return None;
            };
            match arg_no {
                0 => Some(*ret),
                _ => params.get(arg_no as usize - 1).copied(),
            }
        };
        let ranges: Vec<(u32, Arc<Vec<Attribute>>)> = info
            .args
            .iter()
            .filter_map(|(arg_no, set)| {
                let arg_no = u32::from(*arg_no);
                let text = crate::intrinsics::arg_attr_text(*set);
                text.contains("range(i32 ").then_some(())?;
                let ty = slot_type(arg_no)?;
                let scalar = match module.types.get(ty) {
                    Type::Vector { elem, .. } => *elem,
                    _ => ty,
                };
                let bits = module.types.get(scalar).int_bits()?;
                Some((
                    arg_no,
                    into_attributes(intrinsic_attributes(&resize_ranges(text, bits), false)),
                ))
            })
            .collect();
        let function = &mut module.functions[id];
        function.attrs = list(info.fn_attrs, true);
        function.ret_attrs = empty_attributes();
        function.set_attr_group(None);
        for index in 0..function.param_count() {
            if !function.param_attrs(index).is_empty() {
                function.set_param_attrs(index, empty_attributes());
            }
        }
        for (arg_no, set) in info.args {
            let text = crate::intrinsics::arg_attr_text(*set);
            if text.is_empty() {
                continue;
            }
            let attrs = ranges
                .iter()
                .find(|(slot, _)| *slot == u32::from(*arg_no))
                .map_or_else(|| list(text, false), |(_, attrs)| Arc::clone(attrs));
            if *arg_no == 0 {
                function.ret_attrs = attrs;
                continue;
            }
            let index = *arg_no as usize - 1;
            if index < function.param_count() {
                function.set_param_attrs(index, attrs);
            }
        }
    }
}

/// Rewrites intrinsic names whose types are missing or not the ones of the
/// signature (`Intrinsic::remangleIntrinsicFunction`).
fn remangle_intrinsic_declarations(module: &mut Module, unique: &mut UniqueNames) {
    let mut names: Vec<(FuncId, MangledName)> = module
        .functions
        .iter()
        .filter_map(|(id, function)| {
            // An invalid signature is left to the verifier.
            let canonical = canonical_intrinsic_name(module, function)?;
            // The name with a number is not known yet.
            let is_wrong = canonical.has_unnamed || canonical.text != module.name(function.name);
            is_wrong.then_some((id, canonical))
        })
        .collect();
    if names.is_empty() {
        return;
    }
    names.sort_by_key(|(id, _)| (module.function_order_of(*id), id.index()));
    let mut renames: Vec<(FuncId, Symbol)> = Vec::new();
    for (id, name) in names {
        let ty = module.functions[id].ty;
        let name = unique.intrinsic_name(module, &name, ty, |_| false);
        if name != module.functions[id].name {
            renames.push((id, name));
        }
    }
    for (id, _) in &renames {
        let temporary = module.intern(&format!(".remangle.{}", id.index()));
        module.rename_function(*id, temporary);
    }
    // Merged declarations are retired as they are found and their
    // references retargeted in one pass afterwards, so N merges cost one walk
    // over the module rather than N.
    let mut retired: Vec<(FuncId, FuncId)> = Vec::new();
    for (id, wanted) in renames {
        // remangleIntrinsicFunction looks the wanted name up among all
        // global values. It reuses a function of the same type; any other
        // occupant is renamed `<name>.renamed` (made unique) with its uses
        // left in place, and a new declaration takes the name.
        if let Some(global) = module.global_named(wanted) {
            let renamed = format!("{}.renamed", module.name(wanted));
            let free = unique.take(module, &renamed);
            module.rename_global(global, free);
        }
        match module.function_named(wanted) {
            Some(existing) if module.functions[existing].ty == module.functions[id].ty => {
                module.functions[existing].calling_conv = module.functions[id].calling_conv;
                module.retire_function(id);
                module.record_replacement(id, existing, None);
                retired.push((id, existing));
            }
            existing => {
                if let Some(existing) = existing {
                    let renamed = format!("{}.renamed", module.name(wanted));
                    let free = unique.take(module, &renamed);
                    module.rename_function(existing, free);
                }
                // The new declaration has nothing of the old one except the
                // calling convention.
                module.rename_function(id, wanted);
                let (ty, calling_conv) =
                    (module.functions[id].ty, module.functions[id].calling_conv);
                module.redeclare_function(id, ty).calling_conv = calling_conv;
            }
        }
    }
    module.redirect_functions(&retired);
}

fn token_text(kind: &TokenKind<'_>) -> String {
    match kind {
        TokenKind::Local(name) => format!("%{name}"),
        TokenKind::Global(name) => format!("@{name}"),
        TokenKind::Comdat(name) => format!("${name}"),
        TokenKind::Meta(name) => format!("!{name}"),
        TokenKind::MetaStr(bytes) => format!("!{}", quote_bytes(bytes)),
        TokenKind::AttrGroup(value) => format!("#{value}"),
        TokenKind::DbgRecord(name) => format!("#{name}"),
        TokenKind::Ident(text) => text.to_string(),
        TokenKind::Int(value) => value.to_string(),
        TokenKind::WideInt(text) => text.to_string(),
        TokenKind::Float(text) => text.to_string(),
        TokenKind::Str(bytes) => quote_bytes(bytes),
        TokenKind::CStr(bytes) => format!("c{}", quote_bytes(bytes)),
        TokenKind::Punct(ch) => ch.to_string(),
        TokenKind::Ellipsis => "...".to_string(),
        TokenKind::Invalid | TokenKind::Eof => String::new(),
    }
}

/// Appends one token of an attribute argument list: `, ` and `: ` after
/// their punctuation, and a space between two other tokens.
fn push_attr_arg(out: &mut String, kind: &TokenKind<'_>) {
    match kind {
        TokenKind::Punct(',') => out.push_str(", "),
        TokenKind::Punct(':') => out.push_str(": "),
        TokenKind::Punct(ch @ ('(' | ')' | '|')) => out.push(*ch),
        other => {
            if !matches!(out.as_bytes().last(), Some(b'(' | b')' | b'|' | b' ')) {
                out.push(' ');
            }
            out.push_str(&token_text(other));
        }
    }
}

/// Where an attribute list stands, for LLParser's "this attribute does not
/// apply to ..." checks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AttrPlace {
    /// parseFnAttributeValuePairs: functions, call sites and globals.
    Function,
    /// parseFnAttributeValuePairs with InAttrGrp.
    Group,
    /// parseOptionalParamAttrs: parameters and call arguments.
    Parameter,
    /// parseOptionalReturnAttrs.
    Return,
}

/// The keywords parseOptionalParamOrReturnAttrs reads: tokenToAttribute's
/// and `nocapture`. Any other keyword ends the list.
fn is_param_or_return_attr_keyword(text: &str) -> bool {
    crate::attrs::attribute_positions(text).is_some() || text == "nocapture"
}

/// The `lltok::APSInt` a token is: its value in two's complement, whether it
/// is signed, and the fewest bits that hold it, which LLLexer gives it. `None`
/// for any other token. A number that needs more than 128 bits is any one of
/// 129.
fn apsint(token: &Token<'_>) -> Option<(u128, bool, u32)> {
    let signed = token.negative;
    match token.kind {
        TokenKind::Int(0) => Some((0, signed, 1)),
        TokenKind::Int(value) if signed => Some((value, true, 129 - (!value).leading_zeros())),
        TokenKind::Int(value) => Some((value, false, 128 - value.leading_zeros())),
        TokenKind::WideInt(text) => {
            let zeros = text.trim_start_matches(['s', 'u']).strip_prefix("0x");
            match zeros {
                Some(zeros) if zeros.bytes().all(|byte| byte == b'0') => {
                    Some((0, signed, u32::try_from(zeros.len()).ok()?.checked_mul(4)?))
                }
                _ => Some((u128::MAX, signed, 129)),
            }
        }
        _ => None,
    }
}

/// The width that LLLexer gives the integer `s0x...` or `u0x...`: as many bits
/// as the value needs, or for zero all that the digits have.
fn hex_width(text: &[u8]) -> Option<u32> {
    let digits = text
        .strip_prefix(b"s0x")
        .or_else(|| text.strip_prefix(b"u0x"))?;
    let zeros = digits.iter().take_while(|&&digit| digit == b'0').count();
    let len = u32::try_from(digits.len()).ok()?.checked_mul(4)?;
    let Some(&first) = digits.get(zeros) else {
        return Some(len);
    };
    // A digit has 8 bits here and 4 in the number.
    Some(len - zeros as u32 * 4 + 4 - hex_digit(first)?.leading_zeros())
}

/// `LLParser::parseUInt32`.
fn uint32(token: &Token<'_>) -> Result<u32> {
    let message = match apsint(token) {
        Some((value, false, _)) => match u32::try_from(value) {
            Ok(value) => return Ok(value),
            Err(_) => "expected 32-bit integer (too large)",
        },
        _ => "expected integer",
    };
    Err(Error::parse_at(message, token.span))
}

/// The low 192 bits of a [`TokenKind::WideInt`], in two's complement, and
/// whether it has no other ones.
fn wide_int(text: &str) -> ([u64; 3], bool) {
    let (radix, digits) = match text.trim_start_matches(['s', 'u']).strip_prefix("0x") {
        Some(digits) => (16, digits),
        None => (10, text.trim_start_matches('-')),
    };
    let mut limbs = [0u64; 3];
    let mut fits = true;
    for byte in digits.bytes() {
        let mut carry = u128::from(hex_digit(byte).unwrap_or(0));
        for limb in &mut limbs {
            let value = u128::from(*limb) * radix + carry;
            *limb = value as u64;
            carry = value >> 64;
        }
        fits &= carry == 0;
    }
    if text.starts_with('s') {
        // The highest bit is the sign.
        let digits = digits.trim_start_matches('0');
        let first = digits.bytes().next().and_then(hex_digit).unwrap_or(0);
        let bits = (digits.len() * 4).saturating_sub(first.leading_zeros() as usize - 4);
        for (index, limb) in limbs.iter_mut().enumerate() {
            let used = bits.saturating_sub(index * 64);
            if used < 64 && bits != 0 {
                *limb |= u64::MAX << used;
            }
        }
    } else if text.starts_with('-') {
        let mut carry = true;
        for limb in &mut limbs {
            (*limb, carry) = (!*limb).overflowing_add(u64::from(carry));
        }
    }
    (limbs, fits)
}

/// The text of `range(iN lower, upper)`.
fn range_text(width: u32, lower: i128, upper: i128) -> String {
    let mut text = String::with_capacity(32);
    text.push_str("range(i");
    write_u64(&mut text, u64::from(width));
    text.push(' ');
    write_i128(&mut text, lower);
    text.push_str(", ");
    write_i128(&mut text, upper);
    text.push(')');
    text
}

/// The signed number of `width` bits, all of 128 or more, that `value` has
/// the low bits of. C++ prints the bounds of a range this way.
fn signed_in(width: u32, value: i128) -> i128 {
    let unused = 128u32.saturating_sub(width);
    value << unused >> unused
}

/// The attributes `text` with each `range(i32 lower, upper)` made one of
/// `bits` bits.
fn resize_ranges(text: &str, bits: u32) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("range(i32 ") {
        let (before, range) = rest.split_at(start);
        out.push_str(before);
        let end = range.find(')').map_or(range.len(), |end| end + 1);
        let (range, after) = range.split_at(end);
        match crate::verify_attrs::range_bounds(range) {
            Some((lower, upper)) => out.push_str(&range_text(
                bits,
                signed_in(bits, lower),
                signed_in(bits, upper),
            )),
            None => out.push_str(range),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn alignment_attribute(value: u64) -> Attribute {
    let mut text = String::with_capacity(24);
    text.push_str("align ");
    write_u64(&mut text, value);
    Attribute(text)
}

/// The checks of LLParser::parseOptionalAlignment, reported at `span`.
fn check_alignment(value: u64, span: Span) -> Result<u64> {
    if !value.is_power_of_two() {
        return Err(Error::parse_at("alignment is not a power of two", span));
    }
    if value > MAX_ALIGNMENT {
        return Err(Error::parse_at(
            "huge alignments are not supported yet",
            span,
        ));
    }
    Ok(value)
}

/// LLParser's check after parseEnumAttribute: the attribute `name` at
/// `span` must have the property of `place` (canUseAsFnAttr,
/// canUseAsParamAttr, canUseAsRetAttr). Keywords upgradeMemoryAttr reads
/// and `align` (moved to the function's alignment) pass as function
/// attributes; keywords tokenToAttribute does not know are left alone.
fn attribute_placement_error(name: &str, place: AttrPlace, span: Span) -> Option<Error> {
    use crate::attrs::{FN_ATTR, PARAM_ATTR, RET_ATTR};
    let positions = crate::attrs::attribute_positions(name)?;
    let (allowed, message) = match place {
        AttrPlace::Function | AttrPlace::Group => (
            positions & FN_ATTR != 0
                || name == "align"
                || crate::attrs::LEGACY_MEMORY_KEYWORDS.contains(&name),
            "this attribute does not apply to functions",
        ),
        AttrPlace::Parameter => (
            positions & PARAM_ATTR != 0,
            "this attribute does not apply to parameters",
        ),
        AttrPlace::Return => (
            positions & RET_ATTR != 0,
            "this attribute does not apply to return values",
        ),
    };
    (!allowed).then(|| Error::parse_at(message, span))
}

struct ParsedCall {
    /// An argument that does not fit the explicit function type. LLParser
    /// reports it once a call is parsed, but for an invoke or a callbr only
    /// after the labels, so a malformed label is reported first.
    arg_error: Option<Error>,
    fastmath: FastMath,
    calling_conv: u32,
    attrs: Vec<Attribute>,
    operand_bundles: Vec<OperandBundle>,
    ret_attrs: Vec<Attribute>,
    ret_ty: TypeId,
    fn_ty: TypeId,
    callee: Operand,
    args: Vec<Operand>,
    arg_attrs: Vec<Arc<Vec<Attribute>>>,
    varargs: bool,
}

/// The number in the first `!number`.
#[cold]
fn first_use_of_metadata(source: &str, number: u32) -> Option<Span> {
    let mut lexer = Lexer::new(source);
    let mut after_mark = false;
    while let Some(token) = lexer.next_token().ok()? {
        match token.kind {
            TokenKind::Eof => return None,
            TokenKind::Int(value) if after_mark && value == u128::from(number) => {
                return Some(token.span);
            }
            TokenKind::Meta(text) if text.parse() == Ok(number) => {
                let start = token.span.start as usize + 1;
                return Some(Span::new(start, token.span.end as usize));
            }
            kind => after_mark = matches!(kind, TokenKind::Punct('!')),
        }
    }
    None
}

const METADATA_DENSE_LIMIT: u32 = 1 << 16;

#[derive(Default)]
struct MetadataSlots {
    dense: Vec<Option<MetadataId>>,
    sparse: FastHashMap<u32, MetadataId>,
}

impl MetadataSlots {
    fn get(&self, number: u32) -> Option<MetadataId> {
        match self.dense.get(number as usize) {
            Some(slot) => *slot,
            None => self.sparse.get(&number).copied(),
        }
    }

    fn set(&mut self, number: u32, id: MetadataId) {
        if number < METADATA_DENSE_LIMIT {
            let index = number as usize;
            if self.dense.len() <= index {
                self.dense.resize(index + 1, None);
            }
            self.dense[index] = Some(id);
        } else {
            self.sparse.insert(number, id);
        }
    }

    fn iter(&self) -> impl Iterator<Item = (u32, MetadataId)> + '_ {
        self.dense
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| (*slot).map(|id| (index as u32, id)))
            .chain(self.sparse.iter().map(|(&number, &id)| (number, id)))
    }
}

/// Above this numbered slot, fall back to a name map so a pathological
/// `%4294967295` cannot force a huge allocation.
const SLOT_LOCAL_LIMIT: usize = 1 << 16;

fn slot_index(name: &str) -> Option<usize> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    let mut value = 0usize;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value
            .checked_mul(10)?
            .checked_add(usize::from(byte - b'0'))?;
    }
    (value < SLOT_LOCAL_LIMIT).then_some(value)
}

/// Two-token lookahead without a heap allocation.
///
/// The parser only ever needs the current token and one token after it, so a
/// fixed window avoids the per-token `VecDeque` bookkeeping on the hot path.
struct TokenWindow<'a> {
    slots: [Option<Token<'a>>; 2],
    head: usize,
    len: usize,
}

impl<'a> TokenWindow<'a> {
    fn new() -> Self {
        Self {
            slots: [None, None],
            head: 0,
            len: 0,
        }
    }

    #[inline(always)]
    fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    fn clear(&mut self) {
        self.slots[0] = None;
        self.slots[1] = None;
        self.head = 0;
        self.len = 0;
    }

    #[inline(always)]
    fn push(&mut self, token: Token<'a>) {
        debug_assert!(self.len < 2);
        let index = (self.head + self.len) & 1;
        self.slots[index] = Some(token);
        self.len += 1;
    }

    #[inline(always)]
    fn front(&self) -> &Token<'a> {
        self.slots[self.head]
            .as_ref()
            .expect("parser always keeps a token")
    }

    #[inline(always)]
    fn get(&self, offset: usize) -> &Token<'a> {
        let offset = offset.min(self.len.saturating_sub(1));
        self.slots[(self.head + offset) & 1]
            .as_ref()
            .expect("parser always keeps a token")
    }

    #[inline(always)]
    fn pop_front(&mut self) -> Token<'a> {
        let token = self.slots[self.head]
            .take()
            .expect("parser always keeps a token");
        self.head = (self.head + 1) & 1;
        self.len -= 1;
        token
    }

    /// Takes the first of two tokens, whose place `next` gets as the second.
    #[inline(always)]
    fn advance(&mut self, next: Token<'a>) -> Token<'a> {
        debug_assert_eq!(self.len, 2);
        let slot = &mut self.slots[self.head];
        self.head = (self.head + 1) & 1;
        slot.replace(next).expect("parser always keeps a token")
    }
}

enum DebugFieldValue<'a> {
    Null,
    Meta(MetadataId),
    Str(Vec<u8>),
    Int(u64),
    WideInt(u128),
    BigInt {
        low: u128,
        high: u64,
        negative: bool,
    },
    Signed(i64),
    WideSigned(i128),
    /// The bits of an integer in hexadecimal, and the width that LLLexer gives
    /// it.
    Hex(u128, u32),
    MetaList(Vec<Option<MetadataId>>),
    /// A node written in the field and read up to its first operand or field.
    /// The finished node takes its place, so no list of fields holds one.
    Open(Box<OpenNode<'a>>),
}

/// A metadata node whose operands or fields are still being read.
enum OpenNode<'a> {
    Tuple {
        operands: Vec<MetadataOperand>,
        /// The last operand is complete: a comma or the end follows.
        after: bool,
    },
    Debug(OpenDebugNode<'a>),
}

/// A specialized node whose fields are still being read.
struct OpenDebugNode<'a> {
    tag: Cow<'a, str>,
    span: Span,
    distinct: bool,
    table: &'static [Field],
    values: Vec<(&'a str, DebugFieldValue<'a>)>,
    /// The fields already read, by their place in the table.
    seen: u32,
    /// Fields are usually written in the table's order: look for each from
    /// the one after the last.
    next: usize,
    /// The last field is complete: a comma or the end follows.
    after: bool,
    /// The operands read so far of a list field, and whether the last one is
    /// complete.
    list: Option<Vec<Option<MetadataId>>>,
    after_operand: bool,
}

impl OpenNode<'_> {
    /// Takes the node just read as the operand or field it was read for.
    fn accept(&mut self, id: MetadataId) {
        match self {
            OpenNode::Tuple { operands, after } => {
                operands.push(MetadataOperand::Inline(id));
                *after = true;
            }
            OpenNode::Debug(node) => {
                if let Some(list) = &mut node.list {
                    list.push(Some(id));
                    node.after_operand = true;
                } else {
                    let field = &node.table[node.next - 1];
                    node.values.push((field.name, DebugFieldValue::Meta(id)));
                    node.after = true;
                }
            }
        }
    }
}

enum OperandStart<'a> {
    Operand(MetadataOperand),
    Open(Box<OpenNode<'a>>),
}

fn debug_field<'f, 'a>(
    fields: &'f [(&str, DebugFieldValue<'a>)],
    name: &str,
) -> Option<&'f DebugFieldValue<'a>> {
    fields
        .iter()
        .find_map(|(field, value)| (*field == name).then_some(value))
}

/// A local name, whether it is a number, and where it is.
type LocalName<'a> = (Cow<'a, str>, bool, Span);

/// The integer in the field `name`, or `None` for one that needs over 128 bits.
fn debug_wide_value(fields: &[(&str, DebugFieldValue)], name: &str) -> Option<DebugInt> {
    Some(match debug_field(fields, name) {
        Some(DebugFieldValue::Int(value)) => DebugInt::from_unsigned(u128::from(*value)),
        Some(DebugFieldValue::Signed(value)) => DebugInt::from_negative(i128::from(*value)),
        Some(DebugFieldValue::WideInt(value)) => DebugInt::from_unsigned(*value),
        Some(DebugFieldValue::WideSigned(value)) => DebugInt::from_negative(*value),
        Some(DebugFieldValue::Hex(value, bits)) => DebugInt::new(*value, *bits),
        Some(DebugFieldValue::BigInt { .. }) => return None,
        _ => DebugInt::from_unsigned(0),
    })
}

fn debug_int(fields: &[(&str, DebugFieldValue)], name: &str) -> Option<u64> {
    match debug_field(fields, name)? {
        DebugFieldValue::Int(value) => Some(*value),
        DebugFieldValue::Signed(value) => Some(*value as u64),
        _ => None,
    }
}

fn debug_signed(fields: &[(&str, DebugFieldValue)], name: &str) -> Option<i64> {
    match debug_field(fields, name)? {
        DebugFieldValue::Int(value) => Some(*value as i64),
        DebugFieldValue::Signed(value) => Some(*value),
        _ => None,
    }
}

fn debug_bool(fields: &[(&str, DebugFieldValue)], name: &str) -> Option<bool> {
    match debug_field(fields, name)? {
        DebugFieldValue::Int(value) => Some(*value != 0),
        DebugFieldValue::Signed(value) => Some(*value != 0),
        _ => None,
    }
}

fn parse_checksum_kind(name: &str) -> Option<u64> {
    Some(match name {
        "CSK_MD5" => 1,
        "CSK_SHA1" => 2,
        "CSK_SHA256" => 3,
        _ => return None,
    })
}

pub(crate) fn append_deref_expression(elements: &mut Vec<u64>) {
    // Match DIExpression::foldConstantMath, which drops a trailing
    // `DW_OP_plus_uconst 0` as a no-op.
    while elements.ends_with(&[0x23, 0]) {
        elements.truncate(elements.len() - 2);
    }
    let mut result = Vec::with_capacity(elements.len() + 1);
    let mut inserted = false;
    let mut index = 0;
    while index < elements.len() {
        let op = elements[index];
        let size = debug::expression_op_size(op).min(elements.len() - index);
        if !inserted && (op == 0x9f || op == 0x1000) {
            result.push(0x06);
            inserted = true;
        }
        result.extend_from_slice(&elements[index..index + size]);
        index += size;
    }
    if !inserted {
        result.push(0x06);
    }
    *elements = result;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum UseKey {
    Local {
        function: FuncId,
        local: LocalId,
    },
    Const(ConstId),
    Global(GlobalId),
    Function(FuncId),
    /// A global or function used before its definition.
    Forward(Symbol),
}

#[derive(Clone, Debug)]
struct UseListOrder {
    key: Option<UseKey>,
    indices: Vec<u32>,
    label: bool,
    function: Option<FuncId>,
    block: Option<BlockId>,
}

#[derive(Default)]
struct SummaryText {
    modules: Vec<(u32, SummaryModule)>,
    gvs: Vec<SummaryGvText>,
    type_ids: Vec<TypeIdSummary>,
    /// Where the entry of each name is in `type_ids`: a name has one.
    type_id_index: TypeNameIndex,
    vtables: Vec<SummaryVtableText>,
    vtable_index: TypeNameIndex,
    /// The type that each number stands for.
    type_slots: SummarySlots,
    /// How many entries of types there were.
    type_entries: usize,
    flags: u64,
    block_count: u64,
    saw_flags: bool,
    saw_block_count: bool,
    /// Where each number was first used that no global has so far, and the
    /// same for the summaries of aliases.
    undefined_values: FastHashMap<u32, Span>,
    undefined_aliasees: FastHashMap<u32, Span>,
}

/// The blocks of the function being read, by name.
#[derive(Default)]
struct BlockIds {
    ids: FastHashMap<Symbol, BlockId>,
    /// One bit for each symbol: whether `ids` has it. Every instruction asks
    /// this for the name of its result, and hardly any of them is a block's.
    known: Vec<u64>,
}

impl BlockIds {
    fn bit(symbol: Symbol) -> (usize, u64) {
        ((symbol.raw() / 64) as usize, 1 << (symbol.raw() % 64))
    }

    #[inline(always)]
    fn contains(&self, symbol: Symbol) -> bool {
        let (word, bit) = Self::bit(symbol);
        self.known.get(word).is_some_and(|known| known & bit != 0)
    }

    fn get(&self, symbol: Symbol) -> Option<BlockId> {
        if self.contains(symbol) {
            self.ids.get(&symbol).copied()
        } else {
            None
        }
    }

    fn insert(&mut self, symbol: Symbol, block: BlockId) {
        let (word, bit) = Self::bit(symbol);
        if word >= self.known.len() {
            self.known.resize(word + 1, 0);
        }
        self.known[word] |= bit;
        self.ids.insert(symbol, block);
    }

    /// Costs what the function had, not the size of the module.
    fn clear(&mut self) {
        for &symbol in self.ids.keys() {
            self.known[Self::bit(symbol).0] = 0;
        }
        self.ids.clear_for_reuse();
    }
}

/// The blocks of one function that `blockaddress` named before its body.
struct ForwardBlockAddresses {
    /// Where the function was named first.
    span: Span,
    blocks: Vec<ForwardBlockAddress>,
    index: FastHashMap<Symbol, usize>,
}

struct ForwardBlockAddress {
    constant: ConstId,
    name: Symbol,
    span: Span,
}

struct SummaryGvText {
    slot: u32,
    guid: Option<u64>,
    name: Option<String>,
    /// How many entries of types were before this one.
    known_types: usize,
    summaries: Vec<SummaryValueText>,
}

/// A type that a summary names: the number of its entry, or its GUID if the
/// index has no entry for it.
#[derive(Clone, Copy)]
enum SummaryTypeText {
    Slot(u32, Span),
    Guid(u64),
}

#[derive(Default)]
struct SummaryValueText {
    kind: String,
    module_slot: Option<u32>,
    flags: SummaryFlags,
    insts: u64,
    func_flags: u64,
    refs: Vec<(u32, RefKind)>,
    calls: Vec<(u32, u8, bool)>,
    var_readonly: bool,
    var_writeonly: bool,
    var_constant: bool,
    vcall_visibility: u8,
    vtable_funcs: Vec<(u32, u64)>,
    aliasee: Option<u32>,
    type_tests: Vec<SummaryTypeText>,
    type_test_assume_vcalls: Vec<(SummaryTypeText, u64)>,
    type_checked_load_vcalls: Vec<(SummaryTypeText, u64)>,
    type_test_assume_const_vcalls: Vec<(SummaryTypeText, u64, Vec<u64>)>,
    type_checked_load_const_vcalls: Vec<(SummaryTypeText, u64, Vec<u64>)>,
    allocs: Vec<AllocInfo>,
    callsites: Vec<SummaryCallsiteText>,
}

struct SummaryCallsiteText {
    callee: Option<u32>,
    clones: Vec<u64>,
    stack_ids: Vec<u64>,
}

struct SummaryVtableText {
    guid: u64,
    name: String,
    /// Offsets with the number of the vtable, and how many globals had their
    /// entry by then.
    entries: Vec<(u64, u32, usize)>,
}

/// What each number of a summary stands for. LLParser takes a number that is
/// given twice, so that depends on where the number is used.
#[derive(Default)]
struct SummarySlots {
    entries: FastHashMap<u32, SummarySlot>,
}

/// The entries with one number: the position of each among all, and its GUID.
enum SummarySlot {
    One((usize, u64)),
    Many(Vec<(usize, u64)>),
}

impl SummarySlots {
    fn insert(&mut self, slot: u32, position: usize, guid: u64) {
        use std::collections::hash_map::Entry;
        let new = (position, guid);
        match self.entries.entry(slot) {
            Entry::Vacant(entry) => {
                entry.insert(SummarySlot::One(new));
            }
            Entry::Occupied(mut entry) => match entry.get_mut() {
                SummarySlot::One(first) => {
                    let entries = vec![*first, new];
                    entry.insert(SummarySlot::Many(entries));
                }
                SummarySlot::Many(entries) => entries.push(new),
            },
        }
    }

    /// The entries with a number, and how many of them were among the first
    /// `known` entries of all.
    fn split(&self, slot: u32, known: usize) -> Option<(&[(usize, u64)], usize)> {
        let entries = match self.entries.get(&slot)? {
            SummarySlot::One(entry) => core::slice::from_ref(entry),
            SummarySlot::Many(entries) => entries,
        };
        let before = entries.partition_point(|(position, _)| *position < known);
        Some((entries, before))
    }

    /// The global that `slot` stands for after `known` entries: the last one
    /// before with that number, or else the next one.
    fn global(&self, slot: u32, known: usize) -> Option<u64> {
        let (entries, before) = self.split(slot, known)?;
        Some(entries[before.saturating_sub(1)].1)
    }

    /// The type that `slot` stands for after `known` entries: only the next
    /// one with that number.
    fn next_type(&self, slot: u32, known: usize) -> Option<u64> {
        let (entries, before) = self.split(slot, known)?;
        entries.get(before).map(|(_, guid)| *guid)
    }
}

#[derive(Clone, Copy)]
enum AggregateOpener {
    Array,
    Vector,
    Struct,
    PackedStruct,
}

struct AggregateFrame {
    /// The type written before the aggregate, which LLParser's
    /// convertValIDToValue checks the built constant against.
    ty: TypeId,
    opener: AggregateOpener,
    /// LLParser's `ID.Loc`: the opening bracket.
    open: Span,
    /// LLParser's `FirstEltLoc`: the token after the opening bracket.
    first: Span,
    /// The written type of the first element.
    first_ty: Option<TypeId>,
    /// The first element whose written type differs from the first
    /// element's (arrays, vectors) or from the struct field (structs).
    mismatch: Option<usize>,
    values: Vec<ConstId>,
}

impl AggregateFrame {
    fn new(ty: TypeId, opener: AggregateOpener, open: Span, first: Span) -> Self {
        Self {
            ty,
            opener,
            open,
            first,
            first_ty: None,
            mismatch: None,
            values: Vec::new(),
        }
    }

    fn close(&self) -> char {
        match self.opener {
            AggregateOpener::Array => ']',
            AggregateOpener::Vector => '>',
            AggregateOpener::Struct | AggregateOpener::PackedStruct => '}',
        }
    }

    /// Notes the written type of the next element, in O(1).
    fn note_element_type(&mut self, elem_ty: TypeId, types: &crate::ty::TypeTable) {
        let index = self.values.len();
        if self.mismatch.is_some() {
            return;
        }
        match self.opener {
            AggregateOpener::Array | AggregateOpener::Vector => match self.first_ty {
                None => self.first_ty = Some(elem_ty),
                Some(first) if first != elem_ty => self.mismatch = Some(index),
                Some(_) => {}
            },
            AggregateOpener::Struct | AggregateOpener::PackedStruct => {
                if let Some((fields, _)) = types.struct_body(self.ty)
                    && let Some(&field) = fields.get(index)
                    && field != elem_ty
                {
                    self.mismatch = Some(index);
                }
            }
        }
    }
}

/// A constant whose operands or elements are still being read.
struct OpenConstant {
    kind: OpenConstantKind,
    /// The type the constant is used as, which may be `INVALID_TYPE`.
    ty: TypeId,
    span: Span,
    /// Where its operands start in `Parser::open_operands`.
    operands: usize,
    /// The written type of the operand being read.
    operand_ty: TypeId,
    uses: Option<UseScope>,
}

enum OpenConstantKind {
    Aggregate(AggregateFrame),
    Gep {
        flags: u32,
        inrange: Option<(i128, i128)>,
        source_ty: TypeId,
    },
    ExtractElement,
    InsertElement,
    ShuffleVector,
    Splat,
    Ptrauth,
    NoCfi,
    DsoLocalEquivalent,
    Cast(CastOp),
    Binary {
        op: BinOp,
        flags: u32,
    },
}

/// What was there when a constant with its own use frame started.
#[derive(Clone, Copy)]
struct UseScope {
    constants: usize,
    results: usize,
}

/// The use-list ranks of one value, indexed by use creation order.
///
/// A new use gets rank zero and shifts every existing rank up; the ranks are
/// materialized lazily so a module without directives never allocates them.
#[derive(Default)]
struct UseOrder {
    total: u32,
    ranks: Vec<u32>,
    /// The constant that makes the last use, if one does.
    last_user: Option<ConstId>,
    /// The uses made by the same constant as the use before them.
    joined: Vec<u32>,
}

impl UseOrder {
    fn record(&mut self, user: Option<ConstId>) {
        if user.is_some() && user == self.last_user {
            self.joined.push(self.total);
        }
        self.last_user = user;
        self.total += 1;
    }

    /// `Value::replaceAllUsesWith` a new value: it moves the first use of the
    /// list to the front of the new one until none is left, so the order is
    /// reversed. A constant with several uses moves all of them at once, in
    /// operand order (`replaceOperandsInPlace`).
    fn replace_value(&mut self) {
        self.materialize();
        let total = self.total as usize;
        let mut by_rank = vec![0u32; total];
        for (id, &rank) in self.ranks.iter().enumerate() {
            by_rank[rank as usize] = id as u32;
        }
        let joined = |id: u32| self.joined.binary_search(&id).is_ok();
        let mut moved = vec![false; total];
        let mut next = total as u32;
        for id in by_rank {
            if moved[id as usize] {
                continue;
            }
            let mut first = id;
            while joined(first) {
                first -= 1;
            }
            let mut current = first;
            loop {
                next -= 1;
                self.ranks[current as usize] = next;
                moved[current as usize] = true;
                current += 1;
                if !joined(current) {
                    break;
                }
            }
        }
    }

    fn materialize(&mut self) {
        let total = self.total as usize;
        if self.ranks.len() == total {
            return;
        }
        let old = self.ranks.len();
        let mut ranks = vec![0u32; total];
        for (id, rank) in ranks.iter_mut().enumerate().skip(old) {
            *rank = (total - 1 - id) as u32;
        }
        let shift = (total - old) as u32;
        for (rank, previous) in ranks.iter_mut().zip(&self.ranks) {
            *rank = previous + shift;
        }
        self.ranks = ranks;
    }
}

/// The first token of a type.
#[derive(Clone, Copy)]
enum TypeStart {
    /// The token is a whole type, before any suffixes.
    Type(TypeId),
    /// `[`, `<`, `{`, or `t` for `target`.
    Open(char),
}

/// A type whose nested types are still being read.
enum OpenType {
    Array {
        len: u64,
        element_span: Span,
    },
    Vector {
        size: u64,
        size_span: Span,
        scalable: bool,
        element_span: Span,
    },
    Struct {
        fields: Vec<TypeId>,
        packed: bool,
        /// Where the field being read starts.
        field_span: Span,
    },
    Function {
        return_type: TypeId,
        params: Vec<TypeId>,
        /// Where the parameter being read starts.
        param_span: Span,
    },
    Target {
        name: String,
        types: Vec<TypeId>,
    },
}

/// The types around the one being read. Most compound types hold only types
/// of one token, so the innermost one does not need the list's allocation.
#[derive(Default)]
struct OpenTypes {
    innermost: Option<OpenType>,
    outer: Vec<OpenType>,
}

impl OpenTypes {
    #[inline]
    fn push(&mut self, ty: OpenType) {
        if let Some(outer) = self.innermost.replace(ty) {
            self.outer.push(outer);
        }
    }

    #[inline]
    fn pop(&mut self) -> Option<OpenType> {
        std::mem::replace(&mut self.innermost, self.outer.pop())
    }
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    tokens: TokenWindow<'a>,
    lex_error: Option<Error>,
    finished: bool,
    module: Module,
    /// Whether to drop debug info the C++ reader would reject once the
    /// module is parsed: off when the caller runs `UpgradeDebugInfo`.
    drop_invalid_debug_info: bool,
    /// Whether the source is a [`MetadataBlock`].
    metadata_only: bool,
    /// LLParser's `PendingDbgRecords` and `PendingDbgInsts`: each debug
    /// record's location and each `!dbg` attachment must be a DILocation
    /// once the module is parsed. Only where each was written is kept, 4
    /// bytes each, in parse order: the check walks the parsed functions
    /// in the same order to find what each one names. Per record, the
    /// offset of its type plus 1, or 0 for no check; the ordinals of the
    /// records that legacy calls became, whose `!dbg` counts as an
    /// attachment; per `!dbg` attachment of an instruction, its offset.
    body_functions: Vec<FuncId>,
    record_location_spans: Vec<u32>,
    legacy_record_ordinals: Vec<u32>,
    attachment_location_spans: Vec<u32>,
    local_names: FastHashMap<Cow<'a, str>, LocalId>,
    /// The blocks of the function being parsed, by name. Looking each label
    /// up in the function was quadratic in its number of blocks.
    block_ids: BlockIds,
    short_locals: FastHashMap<u64, LocalId>,
    local_cache: [LocalCacheEntry; LOCAL_CACHE_LEN],
    local_generation: u32,
    slot_locals: Vec<Option<LocalId>>,
    large_slot_locals: FastHashMap<Cow<'a, str>, LocalId>,
    slot_symbols: Vec<Option<Symbol>>,
    next_value: u32,
    next_unnamed: u64,
    unnamed_symbols: FastHashMap<u32, Symbol>,
    metadata_slots: MetadataSlots,
    metadata_node_cache: FastHashMap<u64, MetadataId>,
    metadata_child_scratch: Vec<MetadataId>,
    debug_node_cache: FastHashMap<u64, MetadataId>,
    empty_di_expression: Option<MetadataId>,
    di_expression_cache: FastHashMap<&'a str, MetadataId>,
    debug_fields: Vec<(&'a str, DebugFieldValue<'a>)>,
    /// Stacks (nested nodes push above their parent and pop when done) of
    /// field and flag-name positions, parallel to `debug_fields`.
    metadata_operand_scratch: Vec<MetadataOperand>,
    metadata_line_cache: FastHashMap<&'a str, MetadataId>,
    metadata_redirects: FastHashMap<MetadataId, MetadataId>,
    /// The numbers in `metadata_redirects`, for [`MetadataBlock`] only.
    redirected_numbers: Option<Vec<(u32, MetadataId)>>,
    metadata_resolved: Vec<bool>,
    next_metadata_order: u32,
    function_shape: Option<(usize, usize, usize, usize)>,
    current_function: Option<FuncId>,
    explicit_function_addrspaces: FastHashSet<Symbol>,
    /// The blocks that `blockaddress` named before the body of their function,
    /// as `LLParser::ForwardRefBlockAddresses`.
    forward_block_addresses: FastHashMap<FuncId, ForwardBlockAddresses>,
    /// Those of the function that is parsed, until the next instruction.
    own_block_addresses: Vec<(ConstId, Symbol, Span)>,
    /// The names of the blocks of the functions that `blockaddress` named
    /// after their body.
    block_names: FastHashMap<FuncId, FastHashMap<Symbol, BlockId>>,
    pending_deref_expressions: Vec<(MetadataId, MetadataId)>,
    deref_expressions: FastHashMap<MetadataId, MetadataId>,
    implicit_intrinsics: FastHashMap<Symbol, Span>,
    /// The first reference to an undeclared `llvm.` name that is not a
    /// call's callee: LLParser rejects it, as intrinsics can only be called.
    intrinsic_non_callee: FastHashMap<Symbol, Span>,
    /// Named struct bodies in definition order, with where C++ would
    /// report the struct recursive (see `parse_top_level`).
    struct_definitions: Vec<(TypeId, Span)>,
    /// The structs that were used before their definition, and where first.
    forward_structs: Vec<(TypeId, Span)>,
    /// The first use of each comdat that was not defined at that point.
    forward_comdats: FastHashMap<Symbol, Span>,
    implicit_functions: FastHashMap<FuncId, Symbol>,
    /// Where each implicitly declared function was first referenced:
    /// LLParser reports an invalid intrinsic signature there.
    implicit_spans: FastHashMap<FuncId, Span>,
    release: Option<Box<dyn FnMut(usize) + 'a>>,
    // Once an operand names a local before its definition, definitions must
    // reuse the placeholder; before that they can skip the name lookup.
    saw_forward_local: bool,
    /// The values and blocks that the function names before it defines them,
    /// and where first.
    forward_locals: Vec<(LocalId, Span)>,
    forward_blocks: Vec<(BlockId, Span)>,
    /// Where the function first takes a block for a value.
    block_operand: Option<Span>,
    // Tracks whether any function or global can live outside address space 0.
    // When nothing does, the deferred call-address-space check cannot fail.
    program_addrspace: Cell<Option<u32>>,
    align_cache: Vec<Option<(u64, u64)>>,
    /// Whether a constant is all zeros, cached per `ConstId`. Nested
    /// aggregates otherwise made each enclosing aggregate rescan its subtree.
    zero_constants: FastHashMap<ConstId, bool>,
    use_orders: FastHashMap<UseKey, UseOrder>,
    /// The globals and functions defined so far, if uses are recorded.
    defined_uses: FastHashMap<Symbol, UseKey>,
    uselistorder: Vec<UseListOrder>,
    /// Uses of each block of the current function, by block index, counted at
    /// its first `uselistorder label`. Only directives can follow that one,
    /// so the counts hold until the body ends.
    block_uses: Option<Vec<usize>>,
    record_uses: bool,
    /// LLVM uniques constant expressions, so a repeated expression is one
    /// value whose operands are used once. Only modules with `uselistorder`
    /// directives intern them, as nothing else can observe the difference.
    intern_exprs: bool,
    const_exprs: FastHashMap<(TypeId, ConstExpr), ConstId>,
    /// The uses each constant being parsed makes of its operands, one frame
    /// per nesting level. A frame counts only if its constant is built: not
    /// when it already existed or folded to another constant.
    use_frames: Vec<Vec<UseKey>>,
    /// Constants returned by the frames under the current one.
    frame_results: Vec<ConstId>,
    /// The constants being read, each inside the one before it, and the
    /// operands read so far. Nested constants are kept here, so the nesting
    /// depth of the input does not use the thread's stack.
    open_constants: Vec<OpenConstant>,
    open_operands: Vec<Operand>,
    /// Uses of the constants built so far, in the order LLVM creates them:
    /// a constant's operand uses follow those of the constants inside it.
    pending_uses: Vec<(UseKey, ConstId)>,
    saw_debug_record: bool,
    saw_debug_intrinsic: bool,
    /// The type and place of the first use of a global value not yet defined.
    forward_global_types: FastHashMap<Symbol, (TypeId, Span)>,
    /// What `dso_local_equivalent` names before its definition, at its first
    /// use each. C++ keeps them apart from the other uses of a global value.
    dso_local_equivalents: FastHashMap<Symbol, Span>,
    summary_gv_ids: FastHashSet<u32>,
    summary_text: SummaryText,
    pending_global_attr_groups: Vec<(GlobalId, Vec<u32>, Vec<Attribute>)>,
    /// The functions with a list of attributes that is not one group, at the
    /// function or at a call in it.
    pending_attr_lists: Vec<FuncId>,
    /// Whether a call in the current function has such a list.
    has_attr_list: bool,
    referenced_attr_groups: FastHashSet<u32>,
    /// Type spellings contributed by the attribute group being parsed, so
    /// replacing the group can release them from the module index.
    group_type_keys: Option<Vec<String>>,
}

impl<'a> Parser<'a> {
    fn new(lexer: Lexer<'a>) -> Self {
        Self {
            lexer,
            tokens: TokenWindow::new(),
            lex_error: None,
            finished: false,
            drop_invalid_debug_info: true,
            metadata_only: false,
            body_functions: Vec::new(),
            record_location_spans: Vec::new(),
            legacy_record_ordinals: Vec::new(),
            attachment_location_spans: Vec::new(),
            module: Module::new(),
            local_names: FastHashMap::with_capacity_and_hasher(64, Default::default()),
            block_ids: BlockIds::default(),
            short_locals: FastHashMap::default(),
            local_cache: [LocalCacheEntry::default(); LOCAL_CACHE_LEN],
            local_generation: 1,
            slot_locals: Vec::new(),
            large_slot_locals: FastHashMap::default(),
            slot_symbols: Vec::new(),
            next_value: 0,
            next_unnamed: 0,
            unnamed_symbols: FastHashMap::default(),
            metadata_slots: MetadataSlots::default(),
            metadata_node_cache: FastHashMap::default(),
            metadata_child_scratch: Vec::new(),
            debug_node_cache: FastHashMap::default(),
            empty_di_expression: None,
            di_expression_cache: FastHashMap::default(),
            debug_fields: Vec::new(),
            metadata_operand_scratch: Vec::new(),
            metadata_line_cache: FastHashMap::default(),
            metadata_redirects: FastHashMap::default(),
            redirected_numbers: None,
            metadata_resolved: Vec::new(),
            next_metadata_order: 0,
            function_shape: None,
            current_function: None,
            explicit_function_addrspaces: FastHashSet::default(),
            forward_block_addresses: FastHashMap::default(),
            own_block_addresses: Vec::new(),
            block_names: FastHashMap::default(),
            pending_deref_expressions: Vec::new(),
            deref_expressions: FastHashMap::default(),
            implicit_intrinsics: FastHashMap::default(),
            intrinsic_non_callee: FastHashMap::default(),
            struct_definitions: Vec::new(),
            forward_structs: Vec::new(),
            forward_comdats: FastHashMap::default(),
            implicit_functions: FastHashMap::default(),
            implicit_spans: FastHashMap::default(),
            release: None,
            saw_forward_local: false,
            forward_locals: Vec::new(),
            forward_blocks: Vec::new(),
            block_operand: None,
            program_addrspace: Cell::new(None),
            align_cache: Vec::new(),
            zero_constants: FastHashMap::default(),
            use_orders: FastHashMap::default(),
            defined_uses: FastHashMap::default(),
            uselistorder: Vec::new(),
            block_uses: None,
            record_uses: true,
            intern_exprs: false,
            const_exprs: FastHashMap::default(),
            use_frames: Vec::new(),
            frame_results: Vec::new(),
            open_constants: Vec::new(),
            open_operands: Vec::new(),
            pending_uses: Vec::new(),
            saw_debug_record: false,
            saw_debug_intrinsic: false,
            forward_global_types: FastHashMap::default(),
            dso_local_equivalents: FastHashMap::default(),
            summary_gv_ids: FastHashSet::default(),
            summary_text: SummaryText::default(),
            pending_global_attr_groups: Vec::new(),
            pending_attr_lists: Vec::new(),
            has_attr_list: false,
            referenced_attr_groups: FastHashSet::default(),
            group_type_keys: None,
        }
    }

    // Keep the lexer call in the caller's frame; a second call per token
    // costs more than the inlined copy.
    #[inline(always)]
    fn ensure(&mut self, lookahead: usize) {
        while self.tokens.len() < lookahead && !self.finished {
            let token = self.read_token();
            self.tokens.push(token);
        }
    }

    /// The next token of the input. The last one is the end of the file, or
    /// stands for an error of the lexer.
    #[inline(always)]
    fn read_token(&mut self) -> Token<'a> {
        match self.lexer.next_token() {
            Ok(Some(token)) => token,
            Ok(None) => self.last_token(None),
            Err(error) => self.last_token(Some(error)),
        }
    }

    #[cold]
    #[inline(never)]
    fn last_token(&mut self, error: Option<Error>) -> Token<'a> {
        self.finished = true;
        let mut token = self.lexer.eof_token();
        if let Some(error) = error {
            token.span = error.span.unwrap_or(token.span);
            self.lex_error = Some(error);
        }
        token
    }

    fn release_consumed(&mut self) {
        let Some(release) = &mut self.release else {
            return;
        };
        // Keep a window behind the lexer for diagnostics and token slices.
        release(self.lexer.pos.saturating_sub(64 * 1024));
    }

    fn program_address_space(&self) -> u32 {
        if let Some(addrspace) = self.program_addrspace.get() {
            return addrspace;
        }
        let addrspace = self.module.program_address_space();
        self.program_addrspace.set(Some(addrspace));
        addrspace
    }

    /// `Type::isFirstClassType`. A struct is opaque up to its definition.
    fn is_first_class_type(&self, ty: TypeId) -> bool {
        match self.module.types.get(ty) {
            Type::Void | Type::Function { .. } => false,
            Type::Struct { name: Some(_), .. } => {
                self.module.types.is_defined(ty) && !self.module.types.is_opaque(ty)
            }
            _ => true,
        }
    }

    fn alignment(&mut self, ty: TypeId, preferred: bool) -> u64 {
        let index = ty as usize;
        if self.align_cache.len() <= index {
            self.align_cache.resize(index + 1, None);
        }
        let (abi, pref) = match self.align_cache[index] {
            Some(align) => align,
            None => {
                let align = self.module.type_alignments(ty);
                self.align_cache[index] = Some(align);
                align
            }
        };
        if preferred { pref } else { abi }
    }

    /// `result`, or the error of the lexer that C++ reports in its place:
    /// `LLLexer::Error` gives the lexer's errors the higher priority.
    ///
    /// The window is a token ahead of LLParser, so such an error counts only
    /// once the parser is at its token.
    fn lexer_error_first(&mut self, result: Result<()>) -> Result<()> {
        let lexer_error = if self.at_eof() && self.lex_error.is_some() {
            self.lex_error.take()
        } else if result.is_err() {
            self.lexer.number_error.take()
        } else {
            None
        };
        let Some(lexer_error) = lexer_error else {
            return result;
        };
        let start = |error: &Error| error.span.map_or(0, |span| span.start);
        if start(&lexer_error) > self.peek().span.start {
            return result;
        }
        // The parser may report a token that it has already taken. LLParser
        // is then still at it.
        if let Err(error) = &result
            && let Some(span) = error.span
        {
            let mut lexer = Lexer {
                bytes: self.lexer.bytes,
                pos: span.end as usize,
                ..Lexer::new(self.lexer.source)
            };
            let next = match lexer.next_token() {
                Ok(token) => token.map(|token| token.span.start),
                Err(error) => Some(start(&error)),
            };
            if span.start < start(&lexer_error) && next == Some(start(&lexer_error)) {
                return result;
            }
        }
        Err(lexer_error)
    }

    fn parse_top_level(&mut self) -> Result<()> {
        let result = self.parse_top_level_entities();
        let result = self.lexer_error_first(result);
        // C++ rejects a recursive struct as the definition that closes the
        // cycle is parsed, so nothing after it, and no later error, is seen.
        let definitions: Vec<TypeId> = self.struct_definitions.iter().map(|&(id, _)| id).collect();
        if let Some(index) = self.module.types.first_recursive_definition(&definitions) {
            let (id, span) = self.struct_definitions[index];
            let name = match self.module.types.get(id) {
                Type::Struct {
                    name: Some(name), ..
                } => struct_name(name).to_string(),
                _ => String::new(),
            };
            return Err(Error::parse_at(
                format!("identified structure type '{name}' is recursive"),
                span,
            ));
        }
        result
    }

    fn parse_top_level_entities(&mut self) -> Result<()> {
        // LLParser::parseTargetDefinitions: `target` and `source_filename`
        // lines lead the module, and the data layout is parsed when they
        // end, so only the last one counts. Neither may come later.
        let mut leading = true;
        let mut layout: Option<(String, Span)> = None;
        loop {
            if leading
                && !matches!(
                    self.peek_kind(),
                    TokenKind::Ident(text) if &**text == "target" || &**text == "source_filename"
                )
            {
                leading = false;
                if let Some((value, span)) = layout.take() {
                    crate::module::validate_data_layout(&value)
                        .map_err(|message| Error::parse_at(message, span))?;
                    self.module
                        .set_data_layout((!value.is_empty()).then_some(value));
                    self.program_addrspace.set(None);
                    self.align_cache.clear();
                }
            }
            if self.at_eof() {
                // C++ walks ForwardRefVals, a std::map by name, and reports
                // the first: the smallest name, whatever the hash order.
                let mut failures: Vec<(&str, String, Span)> = self
                    .implicit_intrinsics
                    .iter()
                    .map(|(symbol, span)| {
                        let name = self.module.name(*symbol);
                        (name, format!("unknown intrinsic '{name}'"), *span)
                    })
                    .collect();
                for (&symbol, &span) in &self.intrinsic_non_callee {
                    let function = self.module.function_named(symbol);
                    let defined_function = function.is_some_and(|id| {
                        !self.module.functions[id].is_placeholder
                            && !self.implicit_functions.contains_key(&id)
                    });
                    let defined_global = self
                        .module
                        .global_named(symbol)
                        .is_some_and(|id| self.module.types.is_valid(self.module.globals[id].ty));
                    if defined_function || defined_global {
                        continue;
                    }
                    // Reported where the name was first referenced.
                    let span = match function.and_then(|id| self.implicit_spans.get(&id)) {
                        Some(callee) if callee.start < span.start => *callee,
                        _ => span,
                    };
                    let name = self.module.name(symbol);
                    failures.retain(|(other, _, _)| *other != name);
                    failures.push((
                        name,
                        "intrinsic can only be used as callee".to_string(),
                        span,
                    ));
                }
                if let Some((_, message, span)) = failures.into_iter().min_by(|a, b| a.0.cmp(b.0)) {
                    return Err(Error::parse_at(message, span));
                }
                return Ok(());
            }
            if self.metadata_only
                && !matches!(self.peek_kind(), TokenKind::Meta(_) | TokenKind::Punct('!'))
            {
                return Err(self.error("expected metadata"));
            }
            match self.peek_kind().clone() {
                TokenKind::Ident(text) => match &*text {
                    "source_filename" | "target" if !leading => {
                        return Err(self.error("expected top-level entity"));
                    }
                    "source_filename" => {
                        self.advance();
                        if !self.eat_punct('=') {
                            return Err(self.error("expected '=' after source_filename"));
                        }
                        self.module.source_filename = Some(self.expect_string()?);
                    }
                    "target" => {
                        self.advance();
                        let which = match self.peek_kind() {
                            TokenKind::Ident(which)
                                if &**which == "triple" || &**which == "datalayout" =>
                            {
                                which.clone()
                            }
                            _ => return Err(self.error("unknown target property")),
                        };
                        self.advance();
                        if !self.eat_punct('=') {
                            return Err(self.error(format!("expected '=' after target {which}")));
                        }
                        let span = self.peek().span;
                        let value = self.expect_string()?;
                        if &*which == "datalayout" {
                            layout = Some((value, span));
                        } else {
                            self.module.target_triple = Some(value);
                        }
                    }
                    "attributes" => {
                        let start = self.peek().span;
                        self.advance();
                        self.parse_attribute_group(start)?;
                    }
                    "module" => {
                        self.advance();
                        self.expect_ident_is("asm")?;
                        let mut fragment = crate::module::ModuleAsm::default();
                        if self.eat_punct('(') {
                            loop {
                                let key = self.expect_ident()?;
                                self.expect_punct(':')?;
                                let value = self.expect_string()?;
                                match &*key {
                                    "target_features" => fragment.target_features = Some(value),
                                    "target_cpu" => fragment.target_cpu = Some(value),
                                    other => {
                                        return Err(self.error(format!(
                                            "unknown module asm property `{other}`"
                                        )));
                                    }
                                }
                                if !self.eat_punct(',') {
                                    break;
                                }
                            }
                            self.expect_punct(')')?;
                        }
                        while let TokenKind::Str(bytes) = self.peek_kind() {
                            fragment.text.extend_from_slice(bytes);
                            fragment.text.push(b'\n');
                            self.advance();
                        }
                        if fragment.text.is_empty() {
                            return Err(self.error("module asm requires a string"));
                        }
                        if let Some(previous) = self.module.module_asm.last_mut()
                            && previous.target_features == fragment.target_features
                            && previous.target_cpu == fragment.target_cpu
                        {
                            previous.text.extend_from_slice(&fragment.text);
                        } else {
                            self.module.module_asm.push(fragment);
                        }
                    }
                    "declare" => self.parse_function(true)?,
                    "define" => self.parse_function(false)?,
                    "uselistorder" => self.parse_uselistorder(None)?,
                    _ => return Err(self.error("expected top-level entity")),
                },
                TokenKind::Local(_) => self.parse_type_definition()?,
                TokenKind::Global(_) => self.parse_global()?,
                TokenKind::Comdat(_) => self.parse_comdat()?,
                TokenKind::Meta(_) => self.parse_metadata_line()?,
                TokenKind::Punct('^') => self.parse_summary_line()?,
                TokenKind::Punct('!') => self.parse_metadata_line()?,
                _ => return Err(self.error("expected top-level entity")),
            }
            self.release_consumed();
        }
    }

    fn operand_use_key(&self, operand: Operand) -> Option<UseKey> {
        match operand.kind() {
            OperandKind::Local(id) => self.current_function.map(|function| UseKey::Local {
                function,
                local: id,
            }),
            OperandKind::Const(id) => self.constant_use_key(id),
            OperandKind::Global(id) => Some(UseKey::Global(id)),
            OperandKind::Function(id) => Some(UseKey::Function(id)),
            OperandKind::Metadata(_) => None,
        }
    }

    fn parse_uselistorder(&mut self, mut function: Option<&mut Function>) -> Result<()> {
        let span = self.peek().span;
        self.advance();
        let mut label = false;
        let mut block = None;
        let key = if self.eat_ident("label") {
            let Some(function) = function.as_deref_mut() else {
                return Err(self.error("uselistorder label outside a function"));
            };
            block = Some(self.parse_block_value(function)?);
            label = true;
            None
        } else {
            let ty = self.parse_type()?;
            let value_span = self.peek().span;
            let previous = self.record_uses;
            self.record_uses = false;
            let result = if let Some(function) = function.as_deref_mut() {
                self.parse_value(function, ty)
                    .map(|operand| (self.operand_use_key(operand), operand.ty))
            } else {
                self.parse_uselistorder_value(ty)
            };
            self.record_uses = previous;
            let (key, actual_ty) = result?;
            let key = key.map(|key| self.defined_use_key(key));
            if matches!(
                key,
                Some(UseKey::Global(_) | UseKey::Function(_) | UseKey::Forward(_))
            ) && !matches!(self.module.types.get(ty), Type::Pointer(_))
            {
                return Err(Error::parse_at(
                    "global variable reference must have pointer type",
                    value_span,
                ));
            }
            if actual_ty != ty && matches!(key, Some(UseKey::Local { .. })) {
                return Err(self.error(format!(
                    "uselistorder type '{}' does not match the value type '{}'",
                    llparser_type_string(&self.module.types, ty),
                    llparser_type_string(&self.module.types, actual_ty)
                )));
            }
            key
        };
        self.expect_punct(',')?;
        let indices = self.parse_uselistorder_indexes()?;
        // ConstantData (integers, floats, null, undef, poison, zero) has no
        // use list in C++: `sortUseListOrder` ignores the directive.
        // Arrays and vectors of simple numbers are ConstantDataSequential.
        if let Some(UseKey::Const(id)) = key
            && (self.is_constant_data_sequential(id)
                || !matches!(
                    self.module.constant(id).kind,
                    ConstKind::Aggregate(_) | ConstKind::Expr(_)
                ))
        {
            return Ok(());
        }
        if !label && let Some(key) = key {
            self.apply_uselistorder(key, &indices, span)?;
        }
        if label && let (Some(function), Some(block)) = (function.as_deref(), block) {
            // The directive itself can create the block, after the counting:
            // such a block has no uses.
            let uses = self
                .block_uses
                .get_or_insert_with(|| block_use_counts(function));
            let count = uses.get(block.index()).copied().unwrap_or(0);
            check_use_count(count, indices.len(), span)?;
        }
        self.uselistorder.push(UseListOrder {
            key,
            indices,
            label,
            function: self.current_function,
            block,
        });
        Ok(())
    }

    /// `ConstantDataSequential::isElementTypeCompatible` with only integer
    /// and floating-point elements: such an aggregate is ConstantData.
    fn is_constant_data_sequential(&self, id: ConstId) -> bool {
        let constant = self.module.constant(id);
        let ConstKind::Aggregate(elements) = &constant.kind else {
            return false;
        };
        let elem = match self.module.types.get(constant.ty) {
            Type::Array { elem, .. } | Type::Vector { elem, .. } => *elem,
            _ => return false,
        };
        matches!(
            self.module.types.get(elem),
            Type::Int(8 | 16 | 32 | 64)
                | Type::Float(
                    FloatKind::Half | FloatKind::BFloat | FloatKind::Float | FloatKind::Double
                )
        ) && elements.iter().all(|element| {
            matches!(
                self.module.constant(*element).kind,
                ConstKind::Int(_) | ConstKind::Float(_)
            )
        })
    }

    /// LLParser `parseUseListOrderIndexes`: the list is checked on its own,
    /// before the value's uses, with the same messages at the same places.
    fn parse_uselistorder_indexes(&mut self) -> Result<Vec<u32>> {
        let open = self.peek().span;
        self.expect_punct('{')?;
        if self.at_punct('}') {
            return Err(self.error("expected non-empty list of uselistorder indexes"));
        }
        let mut indices: Vec<u32> = Vec::new();
        // C++ keeps a wrapping sum of index - position and the largest index.
        let mut offset = 0u32;
        let mut max = 0u32;
        let mut ordered = true;
        loop {
            let index = self.expect_uint32()?;
            let position = indices.len() as u32;
            offset = offset.wrapping_add(index.wrapping_sub(position));
            max = max.max(index);
            ordered &= index == position;
            indices.push(index);
            if !self.eat_punct(',') {
                break;
            }
        }
        self.expect_token('}', "expected '}' here")?;
        if indices.len() < 2 {
            return Err(Error::parse_at("expected >= 2 uselistorder indexes", open));
        }
        if offset != 0 || max as usize >= indices.len() {
            return Err(Error::parse_at(
                "expected distinct uselistorder indexes in range [0, size)",
                open,
            ));
        }
        if ordered {
            return Err(Error::parse_at(
                "expected uselistorder indexes to change the order",
                open,
            ));
        }
        Ok(indices)
    }

    /// Resolves a module-level directive target without adding a constant.
    ///
    /// `parse_constant` would create a `ConstKind::Function` or
    /// `ConstKind::Global` for `ptr @g`. That constant is not a use of `@g`;
    /// leaving it in the pool made the merge pass count an extra use.
    fn parse_uselistorder_value(&mut self, ty: TypeId) -> Result<(Option<UseKey>, TypeId)> {
        if let TokenKind::Global(name) = &self.peek().kind {
            let name = name.clone();
            let quoted = self.peek().quoted;
            if !is_unnamed_symbol(&name, quoted) {
                let symbol = self.module.intern(&name);
                if let Some(id) = self.module.function_named(symbol) {
                    self.advance();
                    return Ok((Some(UseKey::Function(id)), ty));
                }
                if let Some(id) = self.module.global_named(symbol) {
                    self.advance();
                    return Ok((Some(UseKey::Global(id)), ty));
                }
            }
        }
        let id = self.parse_constant(ty)?;
        Ok((self.constant_use_key(id), self.module.constant(id).ty))
    }

    /// Applies one directive to the use list as it exists at this point.
    ///
    /// LLParser assigns each existing use the rank at its current position,
    /// then sorts by that rank. Ranks are indexed by use creation order, so a
    /// later use is a new rank-zero entry that shifts the old ranks up.
    fn apply_uselistorder(&mut self, key: UseKey, indices: &[u32], span: Span) -> Result<()> {
        let Some(order) = self.use_orders.get_mut(&key) else {
            return Err(Error::parse_at("value has no uses", span));
        };
        order.materialize();
        let count = order.ranks.len();
        check_use_count(count, indices.len(), span)?;
        let mut seen = vec![false; count];
        for &index in indices {
            let Some(slot) = seen.get_mut(index as usize) else {
                return Err(Error::parse_at(
                    "expected distinct uselistorder indexes in range [0, size)",
                    span,
                ));
            };
            if *slot {
                return Err(Error::parse_at(
                    "expected distinct uselistorder indexes in range [0, size)",
                    span,
                ));
            }
            *slot = true;
        }
        for rank in &mut order.ranks {
            *rank = indices[*rank as usize];
        }
        Ok(())
    }

    /// The final permutation of each value whose order a directive changed.
    ///
    /// A value may have several directives; only the order after the last
    /// one is observable. Label orders are kept verbatim because their
    /// predecessor lists are not tracked here.
    fn finalize_uselistorder(&mut self) -> Vec<ModuleUseListOrder> {
        let directives = std::mem::take(&mut self.uselistorder);
        // validateEndOfModule declares the intrinsics that are still missing.
        for order in &directives {
            if let Some(UseKey::Forward(name)) = order.key
                && !self.defined_uses.contains_key(&name)
                && let Some(id) = self.module.function_named(name)
            {
                self.define_uses(name, UseKey::Function(id));
            }
        }
        let mut emitted = FastHashSet::default();
        let mut result = Vec::with_capacity(directives.len());
        for order in directives {
            if order.label {
                if let Some(block) = order.block {
                    result.push(ModuleUseListOrder {
                        function: order.function,
                        target: UseListTarget::Block(block),
                        indices: order.indices,
                    });
                }
                continue;
            }
            let Some(key) = order.key.map(|key| self.defined_use_key(key)) else {
                continue;
            };
            if !emitted.insert(key) {
                continue;
            }
            let Some(uses) = self.use_orders.get_mut(&key) else {
                continue;
            };
            uses.materialize();
            let indices = uses.ranks.clone();
            if indices.len() < 2 {
                continue;
            }
            let target = match key {
                UseKey::Local { local, .. } => UseListTarget::Local(local),
                UseKey::Const(id) => UseListTarget::Const(id),
                UseKey::Global(id) => UseListTarget::Global(id),
                UseKey::Function(id) => UseListTarget::Function(id),
                UseKey::Forward(_) => continue,
            };
            result.push(ModuleUseListOrder {
                function: order.function,
                target,
                indices,
            });
        }
        result
    }

    fn parse_metadata_line(&mut self) -> Result<()> {
        let mut token = self.take();
        let name = match token.kind {
            TokenKind::Meta(name) => name,
            // `! 0 = ...`: LLLexer reads `!` and the number apart.
            _ => {
                token = self.take();
                let number = uint32(&token)?;
                token.numeric = true;
                Cow::Owned(number.to_string())
            }
        };
        if token.quoted {
            return Err(Error::parse_at(
                "metadata name cannot be quoted",
                token.span,
            ));
        }
        if !self.eat_punct('=') {
            return Err(self.error("expected '=' here"));
        }
        // Identical raw right-hand sides produce identical node contents, so a
        // repeated definition can share the first node without re-tokenizing.
        // Only node definitions are cached; strings and values are cheap to
        // parse and distinct nodes must keep separate identities.
        let line = token
            .numeric
            .then(|| {
                self.at_punct('!')
                    .then(|| self.metadata_line_suffix(token.span.end as usize))
                    .flatten()
            })
            .flatten();
        if token.numeric {
            let number = name
                .parse::<u32>()
                .map_err(|_| metadata_number_error(token.span))?;
            if let Some((suffix, line_end)) = line
                && let Some(&cached) = self.metadata_line_cache.get(suffix)
            {
                if self.metadata_is_defined(number) {
                    self.reset_to_line_end(line_end);
                    return Err(self.metadata_redefinition());
                }
                let id = self.metadata_ref(number)?;
                self.note_metadata_definition(id);
                self.redirect_number(number, id, cached);
                *self.module.metadata.get_mut(id) = Metadata::Node {
                    distinct: false,
                    operands: Vec::new(),
                };
                let line_end = self.redirect_metadata_line_run(suffix, line_end + 1, cached)?;
                self.reset_to_line_end(line_end);
                return Ok(());
            }
            self.parse_metadata_definition(number)?;
            if let Some((suffix, _)) = line
                && let Some(id) = self.metadata_slots.get(number)
                && self.is_metadata_resolved(id)
                && matches!(
                    self.module.metadata(id),
                    Metadata::Node {
                        distinct: false,
                        ..
                    }
                )
            {
                self.metadata_line_cache.insert(suffix, id);
            }
        } else {
            let name = unescape_lexed_name(&name);
            if matches!(self.peek_kind(), TokenKind::Ident(text) if &**text == "distinct") {
                return Err(self.error("named metadata cannot be distinct"));
            }
            let nodes = self.parse_named_metadata_list()?;
            let symbol = self.module.intern(&name);
            if !self.module.add_named_metadata(symbol, nodes) {
                return Err(Error::parse_at(
                    format!("redefinition of named metadata `!{name}`"),
                    token.span,
                ));
            }
        }
        Ok(())
    }

    /// The rest of the line at `start` and where it ends, when it is `=`, one
    /// whole tuple that is not distinct, and at most a line comment.
    ///
    /// Reads no further than those: a line can have any number of definitions,
    /// and may end only with the source.
    fn metadata_line_suffix(&self, start: usize) -> Option<(&'a str, usize)> {
        let source = self.lexer.source;
        // Text that hides bytes does not tell whether two lines are equal.
        if !core::ptr::eq(source.as_bytes(), self.lexer.bytes) {
            return None;
        }
        let bytes = source.as_bytes();
        let mut pos = start;
        for &expected in b"=!" {
            while matches!(bytes.get(pos), Some(b' ' | b'\t')) {
                pos += 1;
            }
            if *bytes.get(pos)? != expected {
                return None;
            }
            pos += 1;
        }
        if *bytes.get(pos)? != b'{' {
            return None;
        }
        let mut depth = 0u32;
        let mut in_string = false;
        loop {
            match *bytes.get(pos)? {
                b'\n' | b'\r' => return None,
                b'"' => in_string = !in_string,
                _ if in_string => {}
                // A comment may hide the end of the tuple.
                b';' | b'/' => return None,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            pos += 1;
        }
        let mut in_comment = false;
        loop {
            pos += 1;
            match *bytes.get(pos)? {
                b'\n' | b'\r' => return Some((&source[start..pos], pos)),
                b';' => in_comment = true,
                b' ' | b'\t' => {}
                _ if in_comment => {}
                _ => return None,
            }
        }
    }

    fn reset_to_line_end(&mut self, line_end: usize) {
        // The cached line parsed successfully once; rewind the lexer and drop
        // lookahead tokens from the skipped body.
        self.tokens.clear();
        self.lexer.pos = line_end;
        self.finished = false;
        self.lex_error = None;
        self.ensure(2);
    }

    fn redirect_metadata_line_run(
        &mut self,
        suffix: &'a str,
        mut cursor: usize,
        cached: MetadataId,
    ) -> Result<usize> {
        let source = self.lexer.source.as_bytes();
        let is_line_end = |byte: &u8| matches!(byte, b'\n' | b'\r');
        let mut last_line_end = cursor - 1;
        loop {
            while source.get(cursor).is_some_and(is_line_end) {
                cursor += 1;
            }
            let Some(rest) = source[cursor..].strip_prefix(b"!") else {
                break;
            };
            let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
            let line_end = cursor + 1 + digits + suffix.len();
            if !rest[digits..].starts_with(suffix.as_bytes())
                || !source.get(line_end).is_some_and(is_line_end)
            {
                break;
            }
            let Ok(number) = self.lexer.source[cursor + 1..cursor + 1 + digits].parse::<u32>()
            else {
                break;
            };
            if self.metadata_is_defined(number) {
                self.reset_to_line_end(line_end);
                return Err(self.metadata_redefinition());
            }
            let id = self.metadata_ref(number)?;
            self.note_metadata_definition(id);
            self.redirect_number(number, id, cached);
            *self.module.metadata.get_mut(id) = Metadata::Node {
                distinct: false,
                operands: Vec::new(),
            };
            last_line_end = line_end;
            cursor = line_end + 1;
        }
        Ok(last_line_end)
    }

    fn metadata_is_defined(&self, number: u32) -> bool {
        self.metadata_slots
            .get(number)
            .is_some_and(|id| !matches!(self.module.metadata(id), Metadata::Placeholder))
    }

    /// LLParser finds a second definition once it has parsed it: at the
    /// token after the definition.
    fn metadata_redefinition(&mut self) -> Error {
        self.error("Metadata id is already used")
    }

    /// Whether a definition can start here, as `parseStandaloneMetadata`
    /// tells: a tuple or a specialized node, not an old-style type.
    fn metadata_definition_error(&self, distinct: bool) -> Option<Error> {
        let span = self.peek().span;
        let after_bang = Span {
            start: span.start + 1,
            end: span.end,
        };
        Some(match self.peek_kind() {
            TokenKind::Punct('!') => return None,
            TokenKind::Meta(_) if self.at_debug_tag() => return None,
            TokenKind::Meta(_) if !self.peek().numeric => self.error("expected metadata type"),
            TokenKind::Meta(_) | TokenKind::MetaStr(_) => {
                Error::parse_at("expected '{' here", after_bang)
            }
            TokenKind::Ident(text)
                if !distinct && (is_debug_typed_value_start(text) || &**text == "void") =>
            {
                self.error("unexpected type in metadata definition")
            }
            _ => self.error("Expected '!' here"),
        })
    }

    fn note_metadata_definition(&mut self, id: MetadataId) {
        self.module
            .note_metadata_definition(id, self.next_metadata_order);
        self.next_metadata_order += 1;
    }

    fn parse_metadata_definition(&mut self, number: u32) -> Result<()> {
        if self.metadata_is_defined(number) {
            let distinct = self.eat_ident("distinct");
            if let Some(error) = self.metadata_definition_error(distinct) {
                return Err(error);
            }
            self.parse_metadata_node_with_resolution(distinct)?;
            return Err(self.metadata_redefinition());
        }
        let is_forward = self.metadata_slots.get(number).is_some();
        let id = self.metadata_ref(number)?;
        if !self.at_ident("distinct")
            && !matches!(self.peek_kind(), TokenKind::MetaStr(_))
            && self.at_punct('!')
            && !self.at_debug_tag()
        {
            let mut operands = std::mem::take(&mut self.metadata_operand_scratch);
            if let Err(error) = self.parse_metadata_node_operands(&mut operands) {
                operands.clear();
                self.metadata_operand_scratch = operands;
                return Err(error);
            }
            // A node is made when its operands are there.
            self.note_metadata_definition(id);
            let resolved = self.metadata_operands_resolved(&operands);
            if resolved {
                let hash = hash_metadata_operands(&operands);
                if let Some(&existing) = self.metadata_node_cache.get(&hash)
                    && existing != id
                    && matches!(
                        self.module.metadata(existing),
                        Metadata::Node { operands: cached, .. } if cached == &operands
                    )
                {
                    self.redirect_number(number, id, existing);
                    *self.module.metadata.get_mut(id) = Metadata::Node {
                        distinct: false,
                        operands: Vec::new(),
                    };
                    operands.clear();
                    self.metadata_operand_scratch = operands;
                    return Ok(());
                }
                self.metadata_node_cache.entry(hash).or_insert(id);
            }
            *self.module.metadata.get_mut(id) = Metadata::Node {
                distinct: false,
                operands,
            };
            self.module.metadata_nodes.push(id);
            if resolved {
                self.mark_metadata_resolved(id);
            }
            return Ok(());
        }
        let metadata = if self.eat_ident("distinct") {
            if let Some(error) = self.metadata_definition_error(true) {
                return Err(error);
            }
            let (metadata, resolved) = self.parse_metadata_node_with_resolution(true)?;
            self.note_metadata_definition(id);
            if resolved {
                self.mark_metadata_resolved(id);
            }
            metadata
        } else if self.at_debug_tag() {
            let (metadata, _) = self.parse_metadata_node_with_resolution(false)?;
            self.note_metadata_definition(id);
            if let Some(hash) = hash_debug_entry(&metadata) {
                // Of two members of a type that is there twice, C++ LLVM keeps
                // the one that got its type first: `merge_equal_nodes` has to
                // see when that was.
                let is_forward_type = is_forward
                    && matches!(
                        &metadata,
                        Metadata::Debug(node) if matches!(node.kind, DebugKind::CompositeType { .. })
                    );
                if !is_forward_type && let Some(existing) = self.cached_debug_node(hash, &metadata)
                {
                    self.redirect_number(number, id, existing);
                    *self.module.metadata.get_mut(id) = Metadata::Node {
                        distinct: false,
                        operands: Vec::new(),
                    };
                    return Ok(());
                }
                // One that has itself as an operand is distinct from here on.
                let mut children = std::mem::take(&mut self.metadata_child_scratch);
                metadata.push_children(&mut children);
                if !children.contains(&id) {
                    self.debug_node_cache.entry(hash).or_insert(id);
                }
                children.clear();
                self.metadata_child_scratch = children;
            }
            metadata
        } else {
            return Err(self
                .metadata_definition_error(false)
                .unwrap_or_else(|| self.error("Expected '!' here")));
        };
        *self.module.metadata.get_mut(id) = metadata;
        self.module.metadata_nodes.push(id);
        Ok(())
    }

    fn empty_di_expression(&mut self) -> MetadataId {
        if let Some(id) = self.empty_di_expression {
            return id;
        }
        let id = self
            .module
            .add_metadata(Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: DebugKind::Expression {
                    elements: Vec::new(),
                },
            })));
        self.empty_di_expression = Some(id);
        id
    }

    /// Returns an earlier equal debug entry, given `metadata`'s
    /// [`hash_debug_entry`].
    fn cached_debug_node(&self, hash: u64, metadata: &Metadata) -> Option<MetadataId> {
        let existing = *self.debug_node_cache.get(&hash)?;
        (self.module.metadata(existing) == metadata).then_some(existing)
    }

    /// The nodes of `LLParser::parseNamedMetadata`: numbers, and expressions,
    /// which are the only nodes it reads in place.
    fn parse_named_metadata_list(&mut self) -> Result<Vec<MetadataId>> {
        if !self.eat_punct('!') {
            return Err(self.error("Expected '!' here"));
        }
        self.expect_punct('{')?;
        let mut nodes = Vec::new();
        if self.eat_punct('}') {
            return Ok(nodes);
        }
        loop {
            let token = self.take();
            // LLLexer reads `!` apart from what follows it, a name aside.
            let after_bang = Span {
                start: token.span.start + 1,
                end: token.span.end,
            };
            match token.kind {
                TokenKind::Meta(name) if token.numeric => {
                    let number = name.parse::<u32>().map_err(|_| {
                        Error::parse_at("expected 32-bit integer (too large)", after_bang)
                    })?;
                    nodes.push(self.metadata_ref(number)?);
                }
                TokenKind::Meta(name) if name == "DIExpression" => {
                    let (node, _) = self.parse_debug_node(name, token.span, false)?;
                    let hash = hash_debug_entry(&node);
                    let existing = hash.and_then(|hash| self.cached_debug_node(hash, &node));
                    nodes.push(existing.unwrap_or_else(|| {
                        let id = self.add_inline_node(node, true);
                        if let Some(hash) = hash {
                            self.debug_node_cache.entry(hash).or_insert(id);
                        }
                        id
                    }));
                }
                TokenKind::Meta(name) if name == "DIArgList" => {
                    return Err(Error::parse_at(
                        "found DIArgList outside of function",
                        token.span,
                    ));
                }
                // `! 0`.
                TokenKind::Punct('!') => nodes.push(self.parse_metadata_number()?),
                TokenKind::MetaStr(_) => {
                    return Err(Error::parse_at("expected integer", after_bang));
                }
                _ => return Err(Error::parse_at("Expected '!' here", token.span)),
            }
            if !self.eat_metadata_comma() {
                break;
            }
        }
        if !self.eat_punct('}') {
            return Err(self.error("expected end of metadata node"));
        }
        Ok(nodes)
    }

    /// `LLParser::parseMDNodeID`, after a `!` that the lexer read apart from
    /// the number.
    fn parse_metadata_number(&mut self) -> Result<MetadataId> {
        let number = self.expect_uint32()?;
        self.metadata_ref(number)
    }

    /// `LLParser::parseSpecializedMDNode`, from the token after the node's
    /// name. The caller has checked `tag` with [`debug::is_tag`].
    fn parse_debug_node(
        &mut self,
        tag: Cow<'a, str>,
        tag_span: Span,
        distinct: bool,
    ) -> Result<(Metadata, bool)> {
        match self.parse_debug_node_without_fields(&tag, tag_span, distinct)? {
            Some(metadata) => Ok((metadata, true)),
            None => {
                let node = self.open_debug_node(tag, tag_span, distinct);
                self.parse_open_node(node)
            }
        }
    }

    /// Reads the rest of `node`. The nodes around the one being read are kept
    /// in a list, so the nesting depth of the input does not use the thread's
    /// stack. Returns whether every operand is a resolved node, too.
    fn parse_open_node(&mut self, mut node: OpenNode<'a>) -> Result<(Metadata, bool)> {
        let mut outer = Vec::new();
        loop {
            let nested = match &mut node {
                OpenNode::Tuple { operands, after } => self.read_tuple_operands(operands, after)?,
                OpenNode::Debug(debug) => self.read_debug_fields(debug)?,
            };
            if let Some(nested) = nested {
                outer.push(std::mem::replace(&mut node, *nested));
                continue;
            }
            let (metadata, resolved) = match &mut node {
                OpenNode::Tuple { operands, .. } => {
                    let operands = std::mem::take(operands);
                    let resolved = self.metadata_operands_resolved(&operands);
                    let distinct = false;
                    (Metadata::Node { distinct, operands }, resolved)
                }
                OpenNode::Debug(debug) => (self.finish_debug_node(debug)?, true),
            };
            let Some(parent) = outer.pop() else {
                return Ok((metadata, resolved));
            };
            node = parent;
            node.accept(self.add_inline_node(metadata, resolved));
        }
    }

    fn add_inline_node(&mut self, metadata: Metadata, resolved: bool) -> MetadataId {
        let id = self.module.add_metadata(metadata);
        // It is older than the node that it is in, and than a later one that is
        // equal to it.
        self.note_metadata_definition(id);
        if resolved {
            self.mark_metadata_resolved(id);
        }
        id
    }

    /// Reads a specialized node up to its first field, or all of it when it
    /// has no fields.
    fn parse_debug_node_without_fields(
        &mut self,
        tag: &str,
        span: Span,
        distinct: bool,
    ) -> Result<Option<Metadata>> {
        if !distinct && matches!(tag, "DICompileUnit" | "DIAssignID") {
            let parens = if tag == "DIAssignID" { "()" } else { "" };
            return Err(Error::parse_at(
                format!("missing 'distinct', required for !{tag}{parens}"),
                span,
            ));
        }
        self.expect_debug_punct('(')?;
        let kind = if tag == "DIExpression" {
            let elements = self.parse_debug_expression_elements()?;
            DebugKind::Expression { elements }
        } else if tag == "DIAssignID" {
            self.expect_debug_punct(')')?;
            DebugKind::AssignId
        } else {
            return Ok(None);
        };
        Ok(Some(Metadata::Debug(Box::new(DebugNode {
            distinct,
            kind,
        }))))
    }

    /// A specialized node before its first field.
    #[inline(always)]
    fn open_debug_node(&mut self, tag: Cow<'a, str>, span: Span, distinct: bool) -> OpenNode<'a> {
        let table = debug_fields::fields(&tag);
        let mut values = std::mem::take(&mut self.debug_fields);
        values.clear();
        OpenNode::Debug(OpenDebugNode {
            tag,
            span,
            distinct,
            table,
            values,
            seen: 0,
            next: 0,
            after: false,
            list: None,
            after_operand: false,
        })
    }

    /// Reads the fields of `node` up to its end, or up to a node written
    /// inside it, which it returns.
    fn read_debug_fields(
        &mut self,
        node: &mut OpenDebugNode<'a>,
    ) -> Result<Option<Box<OpenNode<'a>>>> {
        let table = node.table;
        let mut after = node.after;
        if node.list.is_some() {
            if let Some(nested) = self.read_debug_node_list(node)? {
                return Ok(Some(nested));
            }
            after = true;
        }
        loop {
            if after {
                if !self.eat_metadata_comma() {
                    return Ok(None);
                }
            } else if self.at_punct(')') {
                return Ok(None);
            }
            let label = self.parse_debug_field_label()?;
            let found = (node.next..table.len())
                .chain(0..node.next)
                .find(|&index| table[index].name == label.0);
            let Some(index) = found else {
                return Err(Error::parse_at(
                    format!("invalid field '{}'", label.0),
                    label.1,
                ));
            };
            let field = &table[index];
            if node.seen & (1 << index) != 0 {
                return Err(Error::parse_at(
                    format!("field '{}' cannot be specified more than once", field.name),
                    label.1,
                ));
            }
            node.seen |= 1 << index;
            node.next = index + 1;
            if matches!(field.ty, FieldType::NodeList) {
                self.expect_debug_punct('{')?;
                node.list = Some(Vec::new());
                node.after_operand = false;
                if let Some(nested) = self.read_debug_node_list(node)? {
                    return Ok(Some(nested));
                }
            } else {
                match self.start_debug_field(field)? {
                    DebugFieldValue::Open(nested) => return Ok(Some(nested)),
                    value => node.values.push((field.name, value)),
                }
            }
            after = true;
        }
    }

    /// `MDFieldList` (parseMDNodeVector) after its `{`: reads operands up to
    /// the end of the list, which becomes the field's value, or up to a node
    /// written inside it.
    fn read_debug_node_list(
        &mut self,
        node: &mut OpenDebugNode<'a>,
    ) -> Result<Option<Box<OpenNode<'a>>>> {
        let list = node.list.get_or_insert_default();
        let after = &mut node.after_operand;
        loop {
            let ends = if *after {
                !self.eat_metadata_comma()
            } else {
                self.at_punct('}')
            };
            if ends {
                if !self.eat_punct('}') {
                    return Err(self.error("expected end of metadata node"));
                }
                let list = DebugFieldValue::MetaList(std::mem::take(list));
                node.list = None;
                node.values.push((node.table[node.next - 1].name, list));
                return Ok(None);
            }
            *after = false;
            match self.parse_debug_node_field("operands", true)? {
                DebugFieldValue::Meta(id) => list.push(Some(id)),
                DebugFieldValue::Open(nested) => return Ok(Some(nested)),
                _ => list.push(None),
            }
            *after = true;
        }
    }

    /// Reads the end of a specialized node and builds it.
    fn finish_debug_node(&mut self, node: &mut OpenDebugNode<'a>) -> Result<Metadata> {
        let OpenDebugNode {
            ref tag,
            span,
            distinct,
            table,
            ref mut values,
            seen,
            ..
        } = *node;
        let close = self.peek().span;
        self.expect_debug_punct(')')?;
        // REQUIRE_FIELD: at the closing parenthesis, in the table's order.
        for (index, field) in table.iter().enumerate() {
            if field.required && seen & (1 << index) == 0 {
                return Err(Error::parse_at(
                    format!("missing required field '{}'", field.name),
                    close,
                ));
            }
        }
        let metadata = if tag == "DILocation" {
            Metadata::Location {
                distinct,
                location: self.build_debug_location(values),
            }
        } else {
            let kind = self.build_debug_kind(tag, span, distinct, values)?;
            Metadata::Debug(Box::new(DebugNode { distinct, kind }))
        };
        self.debug_fields = std::mem::take(values);
        Ok(metadata)
    }

    /// `parseToken` with the text LLParser gives in a specialized node.
    fn expect_debug_punct(&mut self, ch: char) -> Result<()> {
        if self.eat_punct(ch) {
            return Ok(());
        }
        Err(self.error(format!("expected '{ch}' here")))
    }

    /// A `LabelStr` token: a name with a colon right after it.
    fn parse_debug_field_label(&mut self) -> Result<(Cow<'a, str>, Span)> {
        let span = self.peek().span;
        let is_label = matches!(self.peek_kind(), TokenKind::Ident(_))
            && matches!(self.peek_kind_at(1), TokenKind::Punct(':'))
            && self.tokens.get(1).span.start == span.end;
        if !is_label {
            return Err(self.error("expected field label here"));
        }
        let TokenKind::Ident(name) = self.take().kind else {
            unreachable!("the label's name was just seen");
        };
        let span = Span {
            end: self.peek().span.end,
            ..span
        };
        self.advance();
        Ok((name, span))
    }

    /// `LLParser::parseMDField` for each type of field.
    fn start_debug_field(&mut self, field: &Field) -> Result<DebugFieldValue<'a>> {
        let name = field.name;
        match field.ty {
            FieldType::Unsigned(limit) => self.parse_debug_unsigned(name, limit),
            FieldType::Signed(min, max) => self.parse_debug_signed(name, min, max),
            FieldType::Integer => {
                self.debug_integer()
                    .ok_or_else(|| self.error("expected integer"))?;
                self.take_debug_integer(name)
            }
            FieldType::Bool => {
                if self.eat_ident("true") {
                    Ok(DebugFieldValue::Int(1))
                } else if self.eat_ident("false") {
                    Ok(DebugFieldValue::Int(0))
                } else {
                    Err(self.error("expected 'true' or 'false'"))
                }
            }
            FieldType::String | FieldType::NonEmptyString => {
                let TokenKind::Str(bytes) = self.peek_kind() else {
                    return Err(self.error("expected string constant"));
                };
                if bytes.is_empty() && matches!(field.ty, FieldType::NonEmptyString) {
                    return Err(self.error(format!("'{name}' cannot be empty")));
                }
                let bytes = bytes.clone().into_owned();
                self.advance();
                Ok(DebugFieldValue::Str(bytes))
            }
            FieldType::Node => self.parse_debug_node_field(name, true),
            FieldType::NonNullNode => self.parse_debug_node_field(name, false),
            FieldType::NodeList => unreachable!("a list field is read operand by operand"),
            FieldType::SignedOrNode if self.debug_integer().is_some() => {
                self.parse_debug_signed(name, i64::MIN, i64::MAX)
            }
            FieldType::Count if self.debug_integer().is_some() => {
                self.parse_debug_signed(name, -1, i64::MAX)
            }
            FieldType::UnsignedOrNode if self.debug_integer().is_some() => {
                self.parse_debug_unsigned(name, u64::MAX)
            }
            FieldType::SignedOrNode | FieldType::UnsignedOrNode => {
                self.parse_debug_node_field(name, true)
            }
            FieldType::Count => self.parse_debug_node_field(name, false),
            FieldType::Named(named) => self.parse_debug_named(name, named),
            FieldType::Flags => self.parse_debug_flags(
                |flag| flag.starts_with("DIFlag"),
                debug::parse_di_flag,
                "debug info flag",
            ),
            FieldType::SubprogramFlags => self.parse_debug_flags(
                |flag| flag.starts_with("DISPFlag"),
                debug::parse_subprogram_flag,
                "subprogram debug info flag",
            ),
            FieldType::ChecksumKind => {
                let kind = match self.peek_kind() {
                    TokenKind::Ident(name) => parse_checksum_kind(name),
                    _ => None,
                };
                let Some(kind) = kind else {
                    // LLParser prints the lexer's last string value: that of
                    // this token if it has one, or else the field's label.
                    let text = match self.peek_kind() {
                        TokenKind::Str(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                        TokenKind::Float(text) => text.to_string(),
                        TokenKind::Ident(text)
                            if ["CSK_", "DW_", "DIFlag", "DISPFlag"]
                                .iter()
                                .any(|prefix| text.starts_with(prefix))
                                || debug::parse_emission_kind(text).is_some()
                                || debug::parse_name_table_kind(text).is_some()
                                || debug::parse_fixed_point_kind(text).is_some()
                                || matches!(self.peek_kind_at(1), TokenKind::Punct(':')) =>
                        {
                            text.to_string()
                        }
                        _ => name.to_string(),
                    };
                    return Err(self.error(format!("invalid checksum kind '{text}'")));
                };
                self.advance();
                Ok(DebugFieldValue::Int(kind))
            }
        }
    }

    /// The integer token at hand (LLLexer's `APSInt`): its value when it
    /// fits, and whether it is signed.
    fn debug_integer(&self) -> Option<(Option<i128>, bool)> {
        let (value, signed, bits) = apsint(self.peek())?;
        // A signed value is in two's complement; one that reads as positive
        // did not fit.
        let number = value as i128;
        let fits = bits <= 128 && (value == 0 || signed == (number < 0));
        Some((fits.then_some(number), signed))
    }

    /// `MDUnsignedField`.
    fn parse_debug_unsigned(&mut self, name: &str, limit: u64) -> Result<DebugFieldValue<'a>> {
        let Some((value, false)) = self.debug_integer() else {
            return Err(self.error("expected unsigned integer"));
        };
        match value.and_then(|value| u64::try_from(value).ok()) {
            Some(value) if value <= limit => {
                self.advance();
                Ok(DebugFieldValue::Int(value))
            }
            _ => Err(self.error(format!("value for '{name}' too large, limit is {limit}"))),
        }
    }

    /// `MDSignedField`.
    fn parse_debug_signed(
        &mut self,
        name: &str,
        min: i64,
        max: i64,
    ) -> Result<DebugFieldValue<'a>> {
        let Some((value, negative)) = self.debug_integer() else {
            return Err(self.error("expected signed integer"));
        };
        // An integer that does not fit is past the limit on its own side.
        let value = value.unwrap_or(if negative { i128::MIN } else { i128::MAX });
        if value < i128::from(min) {
            return Err(self.error(format!("value for '{name}' too small, limit is {min}")));
        }
        if value > i128::from(max) {
            return Err(self.error(format!("value for '{name}' too large, limit is {max}")));
        }
        self.advance();
        Ok(if value < 0 {
            DebugFieldValue::Signed(value as i64)
        } else {
            DebugFieldValue::Int(value as u64)
        })
    }

    /// `MDAPSIntField`, once [`Self::debug_integer`] has seen an integer.
    fn take_debug_integer(&mut self, name: &str) -> Result<DebugFieldValue<'a>> {
        let negative = self.peek().negative;
        if matches!(name, "numerator" | "denominator") {
            let Span { start, end, .. } = self.peek().span;
            let text = self.lexer.bytes.get(start as usize..end as usize);
            let bits = text.and_then(hex_width);
            if let (Some(bits @ 1..=128), TokenKind::Int(value)) = (bits, self.peek_kind()) {
                let value = *value;
                self.advance();
                return Ok(DebugFieldValue::Hex(value, bits));
            }
        }
        let value = match (self.peek_kind(), apsint(self.peek())) {
            (_, Some((value, true, ..=128))) => {
                let signed = value as i128;
                if value != 0 && signed >= 0 {
                    return Err(self.error("negative debug metadata value is out of range"));
                }
                match i64::try_from(signed) {
                    Ok(signed) => DebugFieldValue::Signed(signed),
                    Err(_) => DebugFieldValue::WideSigned(signed),
                }
            }
            (_, Some((value, false, ..=128))) => match u64::try_from(value) {
                Ok(value) => DebugFieldValue::Int(value),
                Err(_) => DebugFieldValue::WideInt(value),
            },
            (TokenKind::WideInt(text), _) => {
                let (mut limbs, true) = wide_int(text) else {
                    return Err(self.error("debug metadata value is too large"));
                };
                if negative {
                    limbs = debug::wide_negate(limbs);
                }
                DebugFieldValue::BigInt {
                    low: u128::from(limbs[0]) | u128::from(limbs[1]) << 64,
                    high: limbs[2],
                    negative,
                }
            }
            // Just below what 128 bits hold.
            (TokenKind::Int(value), _) => DebugFieldValue::BigInt {
                low: value.wrapping_neg(),
                high: 0,
                negative,
            },
            _ => return Err(self.error("expected integer")),
        };
        self.advance();
        Ok(value)
    }

    /// `MDField`.
    fn parse_debug_node_field(
        &mut self,
        name: &str,
        allow_null: bool,
    ) -> Result<DebugFieldValue<'a>> {
        if self.at_ident("null") {
            if !allow_null {
                return Err(self.error(format!("'{name}' cannot be null")));
            }
            self.advance();
            return Ok(DebugFieldValue::Null);
        }
        let starts_metadata = match self.peek_kind() {
            TokenKind::Meta(_) | TokenKind::MetaStr(_) | TokenKind::Local(_) => true,
            TokenKind::Punct(ch) => matches!(ch, '!' | '<' | '[' | '{'),
            TokenKind::Ident(text) => {
                is_debug_typed_value_start(text) || matches!(&**text, "void" | "target")
            }
            _ => false,
        };
        if !starts_metadata {
            return Err(self.error("expected metadata operand"));
        }
        Ok(match self.start_metadata_operand(None)? {
            OperandStart::Operand(MetadataOperand::Null) => DebugFieldValue::Null,
            OperandStart::Operand(MetadataOperand::Inline(id) | MetadataOperand::Node(id)) => {
                DebugFieldValue::Meta(id)
            }
            OperandStart::Open(node) => DebugFieldValue::Open(node),
        })
    }

    /// A `Dwarf*Field` or `*KindField`: a name of its family or a number.
    fn parse_debug_named(&mut self, name: &str, named: &NamedField) -> Result<DebugFieldValue<'a>> {
        if let Some((value, _)) = self.debug_integer() {
            if value == Some(0) && !named.zero {
                return Err(self.error(
                    "value for 'dialect' must be a known DWARF language dialect (DW_LLVM_LANG_DIALECT_simt or DW_LLVM_LANG_DIALECT_tile)",
                ));
            }
            return self.parse_debug_unsigned(name, named.limit);
        }
        let text = match self.peek_kind() {
            TokenKind::Ident(text) if (named.in_family)(text) => text,
            _ => return Err(self.error(format!("expected {}", named.what))),
        };
        let Some(value) = (named.parse)(text) else {
            return Err(self.error(format!("invalid {} '{text}'", named.what)));
        };
        self.advance();
        Ok(DebugFieldValue::Int(value))
    }

    /// `DIFlagField` and `DISPFlagField`: names and numbers joined by `|`.
    fn parse_debug_flags(
        &mut self,
        in_family: fn(&str) -> bool,
        parse: fn(&str) -> Option<u64>,
        what: &str,
    ) -> Result<DebugFieldValue<'a>> {
        let mut flags = 0;
        loop {
            if let Some((value, false)) = self.debug_integer() {
                let value = value
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| self.error("expected 32-bit integer (too large)"))?;
                flags |= u64::from(value);
            } else {
                let text = match self.peek_kind() {
                    TokenKind::Ident(text) if in_family(text) => text,
                    _ => return Err(self.error("expected debug info flag")),
                };
                // The zero flag's name stands for no flag, as in C++.
                match parse(text) {
                    Some(value) if value != 0 => flags |= value,
                    _ => return Err(self.error(format!("invalid {what} '{text}'"))),
                }
            }
            self.advance();
            if !self.eat_punct('|') {
                return Ok(DebugFieldValue::Int(flags));
            }
        }
    }

    /// `LLParser::parseDIExpressionBody`, after the opening parenthesis.
    fn parse_debug_expression_elements(&mut self) -> Result<Vec<u64>> {
        let mut elements = Vec::new();
        if !self.at_punct(')') {
            loop {
                let value = match self.peek_kind() {
                    TokenKind::Ident(name) if name.starts_with("DW_OP_") => {
                        debug::parse_expression_op(name)
                            .ok_or_else(|| self.error(format!("invalid DWARF op '{name}'")))?
                    }
                    TokenKind::Ident(name) if name.starts_with("DW_ATE_") => {
                        debug::parse_attribute_encoding(name).ok_or_else(|| {
                            self.error(format!("invalid DWARF attribute encoding '{name}'"))
                        })?
                    }
                    _ => {
                        let Some((value, false)) = self.debug_integer() else {
                            return Err(self.error("expected unsigned integer"));
                        };
                        value
                            .and_then(|value| u64::try_from(value).ok())
                            .ok_or_else(|| {
                                self.error("element too large, limit is 18446744073709551615")
                            })?
                    }
                };
                elements.push(value);
                self.advance();
                if !self.eat_metadata_comma() {
                    break;
                }
            }
        }
        self.expect_debug_punct(')')?;
        Ok(elements)
    }

    /// Builds a `DILocation` from its fields, whose types limit the column
    /// to 16 bits.
    fn build_debug_location(&self, fields: &[(&str, DebugFieldValue)]) -> debug::DebugLocation {
        debug::DebugLocation {
            line: debug_int(fields, "line").unwrap_or(0) as u32,
            column: debug_int(fields, "column").unwrap_or(0) as u16,
            scope: self.debug_meta(fields, "scope"),
            inlined_at: self.debug_meta(fields, "inlinedAt"),
            implicit_code: debug_bool(fields, "isImplicitCode").unwrap_or(false),
            atom_group: debug::location_atom_group(debug_int(fields, "atomGroup").unwrap_or(0)),
            atom_rank: debug_int(fields, "atomRank").unwrap_or(0) as u8,
        }
    }

    fn build_debug_kind(
        &mut self,
        tag: &str,
        tag_span: Span,
        distinct: bool,
        fields: &[(&str, DebugFieldValue)],
    ) -> Result<DebugKind> {
        if tag == "DIFile"
            && debug_field(fields, "checksumkind").is_some()
                != debug_field(fields, "checksum").is_some()
        {
            // `tokError`: at the token after the node.
            return Err(self.error("'checksumkind' and 'checksum' must be provided together"));
        }
        let kind = match tag {
            "DIFile" => DebugKind::File {
                filename: self.debug_string(fields, "filename"),
                directory: self.debug_string(fields, "directory"),
                checksum_kind: debug_int(fields, "checksumkind").unwrap_or(0) as u32,
                checksum: self.debug_string(fields, "checksum"),
                source: self.debug_string_or_empty(fields, "source"),
            },
            "DIBasicType" => DebugKind::BasicType {
                tag: debug_int(fields, "tag").unwrap_or(0x24) as u32,
                name: self.debug_string(fields, "name"),
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                size: self.debug_meta_or_constant(fields, "size"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                data_size: debug_int(fields, "dataSize").unwrap_or(0) as u32,
                encoding: debug_int(fields, "encoding").unwrap_or(0) as u32,
                extra_inhabitants: debug_int(fields, "num_extra_inhabitants").unwrap_or(0) as u32,
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
            },
            "DIStringType" => DebugKind::StringType {
                tag: debug_int(fields, "tag").unwrap_or(0x12) as u32,
                name: self.debug_string(fields, "name"),
                string_length: self.debug_meta(fields, "stringLength"),
                string_length_exp: self.debug_meta(fields, "stringLengthExpression"),
                string_location_exp: self.debug_meta(fields, "stringLocationExpression"),
                size: self.debug_meta_or_constant(fields, "size"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                encoding: debug_int(fields, "encoding").unwrap_or(0) as u32,
                char_type: self.debug_meta(fields, "charType"),
            },
            "DIMacro" => DebugKind::Macro {
                macinfo: debug_int(fields, "type").unwrap_or(0) as u32,
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                name: self.debug_string(fields, "name"),
                value: self.debug_string(fields, "value"),
            },
            "DIMacroFile" => DebugKind::MacroFile {
                macinfo: debug_int(fields, "type").unwrap_or(3) as u32,
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                file: self.debug_meta(fields, "file"),
                nodes: self.debug_meta(fields, "nodes"),
            },
            "DITemplateTypeParameter" => DebugKind::TemplateTypeParameter {
                name: self.debug_string(fields, "name"),
                ty: self.debug_meta(fields, "type"),
                defaulted: debug_bool(fields, "defaulted").unwrap_or(false),
            },
            "DITemplateValueParameter" => DebugKind::TemplateValueParameter {
                tag: debug_int(fields, "tag").unwrap_or(0x30) as u32,
                name: self.debug_string(fields, "name"),
                ty: self.debug_meta(fields, "type"),
                defaulted: debug_bool(fields, "defaulted").unwrap_or(false),
                value: self.debug_meta(fields, "value"),
            },
            "DINamespace" => DebugKind::Namespace {
                scope: self.debug_meta(fields, "scope"),
                name: self.debug_string(fields, "name"),
                export_symbols: debug_bool(fields, "exportSymbols").unwrap_or(false),
            },
            "DIImportedEntity" => DebugKind::ImportedEntity {
                tag: debug_int(fields, "tag").unwrap_or(0) as u32,
                name: self.debug_string(fields, "name"),
                scope: self.debug_meta(fields, "scope"),
                entity: self.debug_meta(fields, "entity"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                elements: self.debug_meta(fields, "elements"),
            },
            "DIGlobalVariable" => DebugKind::GlobalVariable {
                name: self.debug_string(fields, "name"),
                linkage_name: self.debug_string(fields, "linkageName"),
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                ty: self.debug_meta(fields, "type"),
                is_local: debug_bool(fields, "isLocal").unwrap_or(false),
                is_definition: debug_bool(fields, "isDefinition").unwrap_or(true),
                declaration: self.debug_meta(fields, "declaration"),
                template_params: self.debug_meta(fields, "templateParams"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                annotations: self.debug_meta(fields, "annotations"),
            },
            "DIGlobalVariableExpression" => DebugKind::GlobalVariableExpression {
                variable: self.debug_meta(fields, "var"),
                expression: self.debug_meta(fields, "expr"),
            },
            "DIDerivedType" => {
                let ptr_auth_key = debug_int(fields, "ptrAuthKey").unwrap_or(0);
                let ptr_auth = (ptr_auth_key & 0xf)
                    | (u64::from(
                        debug_bool(fields, "ptrAuthIsAddressDiscriminated").unwrap_or(false),
                    ) << 4)
                    | ((debug_int(fields, "ptrAuthExtraDiscriminator").unwrap_or(0) & 0xffff) << 5)
                    | (u64::from(debug_bool(fields, "ptrAuthIsaPointer").unwrap_or(false)) << 21)
                    | (u64::from(
                        debug_bool(fields, "ptrAuthAuthenticatesNullValues").unwrap_or(false),
                    ) << 22);
                // Without a key there is no PtrAuthData, whatever else is set.
                let ptr_auth = if ptr_auth_key == 0 { 0 } else { ptr_auth };
                DebugKind::DerivedType {
                    tag: debug_int(fields, "tag").unwrap_or(0) as u32,
                    name: self.debug_string(fields, "name"),
                    scope: self.debug_meta(fields, "scope"),
                    file: self.debug_meta(fields, "file"),
                    line: debug_int(fields, "line").unwrap_or(0) as u32,
                    base_type: self.debug_meta(fields, "baseType"),
                    size: self.debug_meta_or_constant(fields, "size"),
                    align: debug_int(fields, "align").unwrap_or(0) as u32,
                    offset: self.debug_meta_or_constant(fields, "offset"),
                    flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                    extra_data: self.debug_meta(fields, "extraData"),
                    // UINT32_MAX is the field's default: no address space.
                    address_space: debug_int(fields, "dwarfAddressSpace")
                        .map(|value| value as u32)
                        .filter(|&value| value != u32::MAX),
                    annotations: self.debug_meta(fields, "annotations"),
                    ptr_auth,
                }
            }
            "DIEnumerator" => {
                let (value, value_high, signed_literal) = match debug_field(fields, "value") {
                    Some(DebugFieldValue::Signed(value)) => (
                        *value as i128 as u128,
                        if *value < 0 { u64::MAX } else { 0 },
                        true,
                    ),
                    Some(DebugFieldValue::WideSigned(value)) => {
                        (*value as u128, if *value < 0 { u64::MAX } else { 0 }, true)
                    }
                    Some(DebugFieldValue::Int(value)) => (*value as u128, 0, false),
                    Some(DebugFieldValue::WideInt(value)) => (*value, 0, false),
                    Some(DebugFieldValue::BigInt {
                        low,
                        high,
                        negative,
                    }) => {
                        if *negative {
                            let (low, high) = debug::negate_wide(*low, *high);
                            (low, high, true)
                        } else {
                            (*low, *high, false)
                        }
                    }
                    _ => (0, 0, false),
                };
                let is_unsigned = debug_bool(fields, "isUnsigned").unwrap_or(false);
                if is_unsigned && signed_literal {
                    return Err(self.error("unsigned enumerator with negative value"));
                }
                if !is_unsigned && !signed_literal && value_high >> 63 != 0 {
                    return Err(self.error("signed DIEnumerator value does not fit in 192 bits"));
                }
                DebugKind::Enumerator {
                    name: self.debug_string(fields, "name"),
                    value,
                    value_high,
                    bit_width: debug::enumerator_bit_width(value, value_high, is_unsigned),
                    is_unsigned,
                }
            }
            "DISubrange" => DebugKind::Subrange {
                count: self.debug_subrange_bound(fields, "count"),
                lower_bound: self.debug_subrange_bound(fields, "lowerBound"),
                upper_bound: self.debug_subrange_bound(fields, "upperBound"),
                stride: self.debug_subrange_bound(fields, "stride"),
            },
            "DIGenericSubrange" => DebugKind::GenericSubrange {
                count: self.debug_generic_bound(fields, "count"),
                lower_bound: self.debug_generic_bound(fields, "lowerBound"),
                upper_bound: self.debug_generic_bound(fields, "upperBound"),
                stride: self.debug_generic_bound(fields, "stride"),
            },
            "DIFixedPointType" => DebugKind::FixedPointType {
                tag: debug_int(fields, "tag").unwrap_or(0x24) as u32,
                name: self.debug_string(fields, "name"),
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                size: self.debug_meta_or_constant(fields, "size"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                encoding: debug_int(fields, "encoding").unwrap_or(0) as u32,
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                kind: debug_int(fields, "kind").unwrap_or(0) as u32,
                factor: debug_int(fields, "factor").unwrap_or(0),
                ratio: Box::new([
                    debug_wide_value(fields, "numerator")
                        .ok_or_else(|| self.error("debug metadata value is too large"))?,
                    debug_wide_value(fields, "denominator")
                        .ok_or_else(|| self.error("debug metadata value is too large"))?,
                ]),
            },
            "DISubrangeType" => DebugKind::SubrangeType {
                name: self.debug_string(fields, "name"),
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                size: self.debug_meta_or_constant(fields, "size"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                base_type: self.debug_meta(fields, "baseType"),
                lower_bound: self.debug_meta_or_constant(fields, "lowerBound"),
                upper_bound: self.debug_meta_or_constant(fields, "upperBound"),
                stride: self.debug_meta_or_constant(fields, "stride"),
                bias: self.debug_meta_or_constant(fields, "bias"),
            },
            "DICompositeType" => DebugKind::CompositeType {
                tag: debug_int(fields, "tag").unwrap_or(0) as u32,
                name: self.debug_string(fields, "name"),
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                base_type: self.debug_meta(fields, "baseType"),
                size: self.debug_meta_or_constant(fields, "size"),
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                offset: self.debug_meta_or_constant(fields, "offset"),
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                elements: self.debug_meta(fields, "elements"),
                runtime_lang: debug_int(fields, "runtimeLang").unwrap_or(0) as u32,
                vtable_holder: self.debug_meta(fields, "vtableHolder"),
                template_params: self.debug_meta(fields, "templateParams"),
                identifier: self.debug_string(fields, "identifier"),
                discriminator: self.debug_meta(fields, "discriminator"),
                data_location: self.debug_meta(fields, "dataLocation"),
                associated: self.debug_meta(fields, "associated"),
                allocated: self.debug_meta(fields, "allocated"),
                rank: self.debug_meta_or_constant(fields, "rank"),
                annotations: self.debug_meta(fields, "annotations"),
                specification: self.debug_meta(fields, "specification"),
                num_extra_inhabitants: debug_int(fields, "num_extra_inhabitants").unwrap_or(0)
                    as u32,
                enum_kind: debug_int(fields, "enumKind").map(|value| value as u32),
                bit_stride: self.debug_meta(fields, "bitStride"),
            },
            "DISubroutineType" => DebugKind::SubroutineType {
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                cc: debug_int(fields, "cc").unwrap_or(0) as u32,
                types: self.debug_meta(fields, "types"),
            },
            "DICompileUnit" => {
                // At the node's name, where LLParser reports checks that
                // involve several fields.
                let node_error = |message: &str| Err(Error::parse_at(message, tag_span));
                let source_name = debug_int(fields, "sourceLanguageName");
                let language = match (debug_int(fields, "language"), source_name) {
                    (None, None) => {
                        return node_error(
                            "missing one of 'language' or 'sourceLanguageName', required for !DICompileUnit",
                        );
                    }
                    (Some(_), Some(_)) => {
                        return node_error(
                            "can only specify one of 'language' and 'sourceLanguageName' on !DICompileUnit",
                        );
                    }
                    (Some(language), None) => language,
                    (None, Some(name)) => name | (1 << 63),
                };
                let source_language_version = debug_int(fields, "sourceLanguageVersion");
                if source_language_version.is_some() && source_name.is_none() {
                    return node_error(
                        "'sourceLanguageVersion' requires an associated 'sourceLanguageName' on !DICompileUnit",
                    );
                }
                DebugKind::CompileUnit {
                    language,
                    file: self.debug_meta(fields, "file"),
                    producer: self.debug_string(fields, "producer"),
                    is_optimized: debug_bool(fields, "isOptimized").unwrap_or(false),
                    flags: self.debug_string(fields, "flags"),
                    runtime_version: debug_int(fields, "runtimeVersion").unwrap_or(0) as u32,
                    split_debug_filename: self.debug_string(fields, "splitDebugFilename"),
                    emission_kind: debug_int(fields, "emissionKind").unwrap_or(0) as u32,
                    enums: self.debug_meta(fields, "enums"),
                    retained_types: self.debug_meta(fields, "retainedTypes"),
                    globals: self.debug_meta(fields, "globals"),
                    imports: self.debug_meta(fields, "imports"),
                    macros: self.debug_meta(fields, "macros"),
                    dwo_id: debug_int(fields, "dwoId").unwrap_or(0),
                    split_debug_inlining: debug_bool(fields, "splitDebugInlining").unwrap_or(true),
                    debug_info_for_profiling: debug_bool(fields, "debugInfoForProfiling")
                        .unwrap_or(false),
                    name_table_kind: debug_int(fields, "nameTableKind").unwrap_or(0) as u32,
                    ranges_base_address: debug_bool(fields, "rangesBaseAddress").unwrap_or(false),
                    sysroot: self.debug_string(fields, "sysroot"),
                    sdk: self.debug_string(fields, "sdk"),
                    source_language_version: source_language_version.unwrap_or(0) as u32,
                    dialect: debug_int(fields, "dialect").unwrap_or(0) as u16,
                }
            }
            "DISubprogram" => {
                let mut sp_flags = debug_int(fields, "spFlags").unwrap_or(0);
                if !fields.iter().any(|(name, _)| *name == "spFlags") {
                    if debug_bool(fields, "isDefinition").unwrap_or(true) {
                        sp_flags |= 8;
                    }
                    if debug_bool(fields, "isOptimized").unwrap_or(false) {
                        sp_flags |= 16;
                    }
                    if debug_bool(fields, "isLocal").unwrap_or(false) {
                        sp_flags |= 4;
                    }
                    match debug_int(fields, "virtuality") {
                        Some(1) => sp_flags |= 1,
                        Some(2) => sp_flags |= 2,
                        _ => {}
                    }
                }
                if sp_flags & 8 != 0 && !distinct {
                    return Err(Error::parse_at(
                        "missing 'distinct', required for !DISubprogram that is a Definition",
                        tag_span,
                    ));
                }
                let mut flags = debug_int(fields, "flags").unwrap_or(0) as u32;
                if flags & (1 << 21) != 0 {
                    flags &= !(1 << 21);
                    sp_flags |= 1 << 8;
                }
                DebugKind::Subprogram {
                    scope: self.debug_meta(fields, "scope"),
                    name: self.debug_string(fields, "name"),
                    linkage_name: self.debug_string(fields, "linkageName"),
                    file: self.debug_meta(fields, "file"),
                    line: debug_int(fields, "line").unwrap_or(0) as u32,
                    ty: self.debug_meta(fields, "type"),
                    scope_line: debug_int(fields, "scopeLine").unwrap_or(0) as u32,
                    containing_type: self.debug_meta(fields, "containingType"),
                    virtual_index: debug_int(fields, "virtualIndex").unwrap_or(0) as u32,
                    this_adjustment: debug_signed(fields, "thisAdjustment").unwrap_or(0),
                    flags,
                    sp_flags: sp_flags as u32,
                    unit: self.debug_meta(fields, "unit"),
                    template_params: self.debug_meta(fields, "templateParams"),
                    declaration: self.debug_meta(fields, "declaration"),
                    retained_nodes: self.debug_meta(fields, "retainedNodes"),
                    thrown_types: self.debug_meta(fields, "thrownTypes"),
                    annotations: self.debug_meta(fields, "annotations"),
                    target_func_name: self.debug_string(fields, "targetFuncName"),
                    key_instructions: debug_bool(fields, "keyInstructions").unwrap_or(false),
                }
            }
            "DILocalVariable" => DebugKind::LocalVariable {
                scope: self.debug_meta(fields, "scope"),
                name: self.debug_string(fields, "name"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                ty: self.debug_meta(fields, "type"),
                arg: debug_int(fields, "arg").unwrap_or(0) as u32,
                flags: debug_int(fields, "flags").unwrap_or(0) as u32,
                align: debug_int(fields, "align").unwrap_or(0) as u32,
                annotations: self.debug_meta(fields, "annotations"),
            },
            "DILexicalBlock" => DebugKind::LexicalBlock {
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                column: debug_int(fields, "column").unwrap_or(0) as u32,
            },
            "DILexicalBlockFile" => DebugKind::LexicalBlockFile {
                scope: self.debug_meta(fields, "scope"),
                file: self.debug_meta(fields, "file"),
                discriminator: debug_int(fields, "discriminator").unwrap_or(0) as u32,
            },
            "DILabel" => {
                DebugKind::Label {
                    scope: self.debug_meta(fields, "scope"),
                    name: self.debug_string(fields, "name"),
                    file: self.debug_meta(fields, "file"),
                    line: debug_int(fields, "line").unwrap_or(0) as u32,
                    column: debug_int(fields, "column").unwrap_or(0) as u32,
                    is_artificial: debug_bool(fields, "isArtificial").unwrap_or(false),
                    // C++ keeps an `unsigned`.
                    coro_suspend_idx: debug_int(fields, "coroSuspendIdx").map(|index| index as u32),
                }
            }
            "DICommonBlock" => DebugKind::CommonBlock {
                scope: self.debug_meta(fields, "scope"),
                declaration: self.debug_meta(fields, "declaration"),
                name: self.debug_string(fields, "name"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
            },
            "DIModule" => DebugKind::Module {
                file: self.debug_meta(fields, "file"),
                scope: self.debug_meta(fields, "scope"),
                name: self.debug_string(fields, "name"),
                config_macros: self.debug_string(fields, "configMacros"),
                include_path: self.debug_string(fields, "includePath"),
                apinotes: self.debug_string(fields, "apinotes"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                is_decl: debug_bool(fields, "isDecl").unwrap_or(false),
            },
            "DIObjCProperty" => DebugKind::ObjCProperty {
                name: self.debug_string(fields, "name"),
                file: self.debug_meta(fields, "file"),
                line: debug_int(fields, "line").unwrap_or(0) as u32,
                setter: self.debug_string(fields, "setter"),
                getter: self.debug_string(fields, "getter"),
                attributes: debug_int(fields, "attributes").unwrap_or(0) as u32,
                ty: self.debug_meta(fields, "type"),
            },
            "GenericDINode" => DebugKind::Generic {
                tag: debug_int(fields, "tag").unwrap_or(0) as u32,
                header: self.debug_string(fields, "header"),
                operands: self.debug_meta_list(fields, "operands").unwrap_or_default(),
            },
            _ => return Err(self.error(format!("unsupported debug metadata `{tag}`"))),
        };
        Ok(kind)
    }

    fn debug_meta(&self, fields: &[(&str, DebugFieldValue)], name: &str) -> Option<MetadataId> {
        match debug_field(fields, name)? {
            DebugFieldValue::Meta(id) => Some(*id),
            DebugFieldValue::Null => None,
            _ => None,
        }
    }

    fn debug_meta_list(
        &self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<Vec<Option<MetadataId>>> {
        match debug_field(fields, name)? {
            DebugFieldValue::MetaList(values) => Some(values.clone()),
            _ => None,
        }
    }

    /// An `MDStringField`: an empty string is no string (`EmptyIs::Null`),
    /// as C++ stores it, so the bitcode writer emits a null operand where
    /// the C++ reader asserts that strings are canonical.
    fn debug_string(
        &mut self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<MetadataId> {
        let id = self.debug_string_or_empty(fields, name)?;
        if let Metadata::String(text) = self.module.metadata(id)
            && text.is_empty()
        {
            return None;
        }
        Some(id)
    }

    /// An `MDStringField` with `EmptyIs::Empty`: `DIFile`'s `source`.
    fn debug_string_or_empty(
        &mut self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<MetadataId> {
        match debug_field(fields, name)? {
            DebugFieldValue::Str(bytes) => Some(self.module.intern_metadata_string(bytes)),
            DebugFieldValue::Meta(id) => Some(*id),
            _ => None,
        }
    }

    fn debug_generic_bound(
        &mut self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<MetadataId> {
        match debug_field(fields, name)? {
            DebugFieldValue::Meta(id) => Some(*id),
            DebugFieldValue::Int(value) => Some(self.debug_const_expression(*value)),
            DebugFieldValue::Signed(value) => Some(self.debug_const_expression(*value as u64)),
            _ => None,
        }
    }

    fn debug_const_expression(&mut self, value: u64) -> MetadataId {
        self.module
            .add_metadata(Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: DebugKind::Expression {
                    elements: vec![0x11, value],
                },
            })))
    }

    /// A bound of a DISubrange. C++ takes two bounds for equal when their
    /// `getSExtValue` is (MDNodeKeyImpl<DISubrange>), whatever their types,
    /// so a narrower constant is widened to i64 here.
    fn debug_subrange_bound(
        &mut self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<MetadataId> {
        let id = self.debug_meta_or_constant(fields, name)?;
        let Metadata::Value { ty, value } = *self.module.metadata(id) else {
            return Some(id);
        };
        let &Type::Int(width @ 1..64) = self.module.types.get(ty) else {
            return Some(id);
        };
        let crate::constant::ConstKind::Int(value) = self.module.constant(value).kind else {
            return Some(id);
        };
        let shift = 128 - width;
        let value = ((value << shift) as i128 >> shift) as u64;
        let ty = self.module.types.int(64);
        let constant = self.module.const_int(ty, u128::from(value));
        Some(self.module.add_metadata_value(ty, constant))
    }

    /// `MDSignedOrMDField` and `MDUnsignedOrMDField`'s metadata: the node
    /// as it is written, or an `i64` constant for an integer.
    fn debug_meta_or_constant(
        &mut self,
        fields: &[(&str, DebugFieldValue)],
        name: &str,
    ) -> Option<MetadataId> {
        match debug_field(fields, name)? {
            DebugFieldValue::Meta(id) => Some(*id),
            DebugFieldValue::Int(value) => {
                let ty = self.module.types.int(64);
                let constant = self.module.const_int(ty, u128::from(*value));
                Some(self.module.add_metadata_value(ty, constant))
            }
            DebugFieldValue::Signed(value) => {
                let ty = self.module.types.int(64);
                let constant = self.module.const_int(ty, u128::from(*value as u64));
                Some(self.module.add_metadata_value(ty, constant))
            }
            DebugFieldValue::WideInt(value) => {
                let ty = self.module.types.int(128);
                let constant = self.module.const_int(ty, *value);
                Some(self.module.add_metadata_value(ty, constant))
            }
            DebugFieldValue::WideSigned(value) => {
                let ty = self.module.types.int(128);
                let constant = self.module.const_int(ty, *value as u128);
                Some(self.module.add_metadata_value(ty, constant))
            }
            _ => None,
        }
    }

    fn parse_metadata_node_with_resolution(&mut self, distinct: bool) -> Result<(Metadata, bool)> {
        if let TokenKind::Meta(name) = self.peek_kind()
            && !self.peek().numeric
            && debug::is_tag(name)
        {
            // Not a node of its own: parseSpecializedMDNode does not know it.
            if name == "DIArgList" {
                return Err(self.error("expected metadata type"));
            }
            let token = self.take();
            let TokenKind::Meta(tag) = token.kind else {
                unreachable!("debug tag token changed");
            };
            return self.parse_debug_node(tag, token.span, distinct);
        }
        self.expect_punct('!')?;
        let mut operands = Vec::new();
        self.parse_metadata_tuple_after_bang(&mut operands)?;
        let resolved = self.metadata_operands_resolved(&operands);
        Ok((Metadata::Node { distinct, operands }, resolved))
    }

    fn metadata_operands_resolved(&self, operands: &[MetadataOperand]) -> bool {
        operands.iter().all(|operand| match operand {
            MetadataOperand::Null => true,
            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => {
                self.is_metadata_resolved(*id)
            }
        })
    }

    fn is_metadata_resolved(&self, id: MetadataId) -> bool {
        self.metadata_resolved
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }

    fn mark_metadata_resolved(&mut self, id: MetadataId) {
        if self.metadata_resolved.len() <= id.index() {
            self.metadata_resolved.resize(id.index() + 1, false);
        }
        self.metadata_resolved[id.index()] = true;
    }

    fn parse_metadata_node_operands(&mut self, operands: &mut Vec<MetadataOperand>) -> Result<()> {
        self.expect_punct('!')?;
        self.parse_metadata_tuple_after_bang(operands)
    }

    fn parse_metadata_tuple_after_bang(
        &mut self,
        operands: &mut Vec<MetadataOperand>,
    ) -> Result<()> {
        if !self.eat_punct('{') {
            return Err(self.error("expected '{' here"));
        }
        operands.clear();
        if self.eat_punct('}') {
            return Ok(());
        }
        loop {
            operands.push(if self.eat_ident("null") {
                MetadataOperand::Null
            } else {
                self.parse_metadata_operand(None)?
            });
            if self.eat_metadata_comma() {
                continue;
            }
            self.expect_token('}', "expected end of metadata node")?;
            break;
        }
        Ok(())
    }

    /// Reads the operands of a tuple up to its end, or up to a node written
    /// inside it, which it returns.
    fn read_tuple_operands(
        &mut self,
        operands: &mut Vec<MetadataOperand>,
        after: &mut bool,
    ) -> Result<Option<Box<OpenNode<'a>>>> {
        loop {
            if *after {
                if !self.eat_metadata_comma() {
                    self.expect_token('}', "expected end of metadata node")?;
                    return Ok(None);
                }
                *after = false;
            }
            if self.eat_ident("null") {
                operands.push(MetadataOperand::Null);
                *after = true;
                continue;
            }
            match self.start_metadata_operand(None)? {
                OperandStart::Operand(operand) => operands.push(operand),
                OperandStart::Open(nested) => return Ok(Some(nested)),
            }
            *after = true;
        }
    }

    /// `LLParser::parseMDNode`: a node, or the number of one.
    fn parse_node(&mut self) -> Result<MetadataId> {
        let token = self.peek();
        let span = token.span;
        let after_bang = Span {
            start: span.start + 1,
            end: span.end,
        };
        let (message, span) = match &token.kind {
            TokenKind::Meta(name) if token.numeric || &**name != "DIArgList" => {
                return self.parse_metadata(None);
            }
            TokenKind::Meta(_) => ("expected metadata type", span),
            TokenKind::MetaStr(_) => ("expected integer", after_bang),
            TokenKind::Punct('!') => match self.peek_kind_at(1) {
                TokenKind::Str(_) => ("expected integer", self.tokens.get(1).span),
                _ => return self.parse_metadata(None),
            },
            _ => ("expected '!' here", span),
        };
        Err(Error::parse_at(message, span))
    }

    /// `LLParser::parseMetadata`.
    fn parse_metadata(&mut self, function: Option<&mut Function>) -> Result<MetadataId> {
        match self.parse_metadata_operand(function)? {
            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Ok(id),
            MetadataOperand::Null => Err(self.error("expected metadata operand")),
        }
    }

    fn parse_metadata_operand(
        &mut self,
        function: Option<&mut Function>,
    ) -> Result<MetadataOperand> {
        match self.start_metadata_operand(function)? {
            OperandStart::Operand(operand) => Ok(operand),
            OperandStart::Open(node) => {
                let (metadata, resolved) = self.parse_open_node(*node)?;
                Ok(MetadataOperand::Inline(
                    self.add_inline_node(metadata, resolved),
                ))
            }
        }
    }

    /// Reads a metadata operand, or a node written in its place up to the
    /// first operand or field of that node.
    fn start_metadata_operand(
        &mut self,
        mut function: Option<&mut Function>,
    ) -> Result<OperandStart<'a>> {
        // C++ reads `!` apart from its string: `! "a"` is one, too.
        let is_apart = self.at_punct('!') && matches!(self.peek_kind_at(1), TokenKind::Str(_));
        if is_apart || matches!(self.peek_kind(), TokenKind::MetaStr(_)) {
            if is_apart {
                self.advance();
            }
            let token = self.take();
            let (TokenKind::MetaStr(bytes) | TokenKind::Str(bytes)) = token.kind else {
                unreachable!("metadata string token changed");
            };
            // With a `:` right after it, the string is a label to LLLexer.
            if self.at_punct(':') && self.peek().span.start == token.span.end {
                let quote = Span {
                    start: token.span.start + u32::from(!is_apart),
                    end: token.span.end,
                };
                return Err(Error::parse_at("expected integer", quote));
            }
            let id = match self.module.metadata_string_id(bytes.as_ref()) {
                Some(id) => id,
                None => self.module.add_metadata_string(bytes.into_owned()),
            };
            self.mark_metadata_resolved(id);
            return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
        }
        if matches!(self.peek_kind(), TokenKind::Meta(_)) {
            let token = self.take();
            let numeric = token.numeric;
            let span = token.span;
            let TokenKind::Meta(name) = token.kind else {
                unreachable!("metadata token changed");
            };
            if !numeric {
                if &*name == "DIArgList" {
                    if function.is_none() {
                        return Err(
                            self.error("DIArgList is only valid in function-local metadata")
                        );
                    }
                    self.expect_punct('(')?;
                    let values = self.parse_debug_arg_list(function.as_deref_mut())?;
                    let id = self
                        .module
                        .add_metadata(Metadata::Debug(Box::new(DebugNode {
                            distinct: false,
                            kind: DebugKind::ArgList { values },
                        })));
                    self.mark_metadata_resolved(id);
                    return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
                }
                if debug::is_tag(&name) {
                    let expression_text = if &*name == "DIExpression" && self.at_punct('(') {
                        let source: &'a str = self.lexer.source;
                        let text = &source[self.peek().span.start as usize..];
                        // A comment may hide the end of the expression.
                        text.find([')', ';', '/', '"'])
                            .map(|end| &text[..=end])
                            .filter(|text| text.ends_with(')'))
                    } else {
                        None
                    };
                    if let Some(text) = expression_text
                        && let Some(&id) = self.di_expression_cache.get(text)
                    {
                        self.expect_punct('(')?;
                        while !self.at_punct(')') {
                            self.advance();
                        }
                        self.expect_punct(')')?;
                        self.mark_metadata_resolved(id);
                        return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
                    }
                    if &*name == "DIExpression"
                        && self.at_punct('(')
                        && matches!(self.peek_kind_at(1), TokenKind::Punct(')'))
                    {
                        self.advance();
                        self.advance();
                        let id = self.empty_di_expression();
                        if let Some(text) = expression_text {
                            self.di_expression_cache.insert(text, id);
                        }
                        self.mark_metadata_resolved(id);
                        return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
                    }
                    let node = self.parse_debug_node_without_fields(&name, span, false)?;
                    let Some(node) = node else {
                        let node = self.open_debug_node(name, span, false);
                        return Ok(OperandStart::Open(Box::new(node)));
                    };
                    let id = self.module.add_metadata(node);
                    if let Some(text) = expression_text {
                        self.di_expression_cache.insert(text, id);
                    }
                    self.mark_metadata_resolved(id);
                    return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
                }
                return Err(Error::parse_at("expected metadata type", span));
            }
            let number = name
                .parse::<u32>()
                .map_err(|_| metadata_number_error(span))?;
            let id = self.metadata_ref(number)?;
            return Ok(OperandStart::Operand(MetadataOperand::Node(id)));
        }
        if self.eat_punct('!') {
            if !self.eat_punct('{') {
                let id = self.parse_metadata_number()?;
                return Ok(OperandStart::Operand(MetadataOperand::Node(id)));
            }
            let operands = Vec::new();
            if self.eat_punct('}') {
                let distinct = false;
                let id = self.add_inline_node(Metadata::Node { distinct, operands }, true);
                return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
            }
            return Ok(OperandStart::Open(Box::new(OpenNode::Tuple {
                operands,
                after: false,
            })));
        }
        let span = self.peek().span;
        let ty = self.parse_type().map_err(|mut error| {
            // LLParser::parseType says so where no type starts.
            if error.message == "expected type" && error.span == Some(span) {
                error.message = "expected metadata operand".to_string();
            }
            error
        })?;
        if matches!(self.module.types.get(ty), Type::Metadata) {
            return Err(Error::parse_at(
                "invalid metadata-value-metadata roundtrip",
                span,
            ));
        }
        if matches!(self.peek_kind(), TokenKind::Local(_)) {
            let Some(function) = function else {
                // LLParser::parseValueAsMetadata: no function, no locals.
                return Err(self.error("invalid use of function-local name"));
            };
            // LocalAsMetadata refers to the value without a use.
            let previous = self.record_uses;
            self.record_uses = false;
            let operand = self.parse_value_forward(function, ty);
            self.record_uses = previous;
            let operand = operand?;
            let OperandKind::Local(local) = operand.kind() else {
                // C++ has no metadata for a block and asserts (divergence D-0044).
                return Err(Error::parse_at("a label cannot be metadata", span));
            };
            let function = self
                .current_function
                .ok_or_else(|| self.error("invalid use of function-local name"))?;
            let id = self.module.add_metadata(Metadata::LocalValue {
                function,
                ty,
                local,
            });
            self.mark_metadata_resolved(id);
            return Ok(OperandStart::Operand(MetadataOperand::Inline(id)));
        }
        // ValueAsMetadata is not a use of the value; only the operands of a
        // constant built here are.
        let value = self.parse_constant_inner(ty)?;
        let id = self.module.add_metadata(Metadata::Value { ty, value });
        self.mark_metadata_resolved(id);
        Ok(OperandStart::Operand(MetadataOperand::Inline(id)))
    }

    fn parse_debug_arg_list(
        &mut self,
        mut function: Option<&mut Function>,
    ) -> Result<Vec<MetadataId>> {
        let mut values = Vec::new();
        if self.eat_punct(')') {
            return Ok(values);
        }
        loop {
            // LLParser::parseValueAsMetadata: a type and a value, no node.
            let no_type = match self.peek_kind() {
                TokenKind::Meta(_) | TokenKind::MetaStr(_) => true,
                TokenKind::Punct(ch) => matches!(ch, '!' | ')' | ','),
                TokenKind::Ident(text) => &**text == "null",
                _ => false,
            };
            if no_type {
                return Err(self.error("expected value-as-metadata operand"));
            }
            let span = self.peek().span;
            let value = self.parse_metadata(function.as_deref_mut());
            values.push(value.map_err(|mut error| {
                if error.message == "expected metadata operand" && error.span == Some(span) {
                    error.message = "expected value-as-metadata operand".to_string();
                }
                error
            })?);
            if !self.eat_metadata_comma() {
                break;
            }
        }
        if !self.eat_punct(')') {
            return Err(self.error("expected ')' here"));
        }
        Ok(values)
    }

    fn upgrade_debug_intrinsic(
        &mut self,
        kind: &InstKind,
        attachments: &[MetadataAttachment],
    ) -> Result<Option<DebugRecord>> {
        let InstKind::Call { data, .. } = kind else {
            return Ok(None);
        };
        let OperandKind::Function(callee) = data.callee.kind() else {
            return Ok(None);
        };
        let suffix = {
            let function = self
                .module
                .functions
                .try_get(callee)
                .ok_or_else(|| self.error("debug intrinsic callee is missing"))?;
            let name = self.module.name(function.name);
            let Some(suffix) = name.strip_prefix("llvm.dbg.") else {
                return Ok(None);
            };
            suffix.to_owned()
        };
        // A call without a location becomes a record without one, which the
        // verifier rejects and `UpgradeDebugInfo` strips.
        let debug_loc = attachments
            .iter()
            .find(|attachment| attachment.kind == "dbg")
            .map(|attachment| attachment.node);
        let arg = |index: usize| match data.args.get(index).map(|operand| operand.kind()) {
            Some(OperandKind::Metadata(id)) => Some(id),
            _ => None,
        };
        let mut record = DebugRecord::new(DebugRecordKind::Value);
        record.debug_loc = debug_loc;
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
                            if matches!(self.module.constant(id).kind, ConstKind::Int(0))
                    );
                    if !zero_offset {
                        return Ok(None);
                    }
                    variable_index = 2;
                    expression_index = 3;
                }
                record.location = arg(0);
                record.variable = arg(variable_index);
                record.expression = arg(expression_index);
                if record.location.is_none()
                    || record.variable.is_none()
                    || record.expression.is_none()
                {
                    return Err(self.error("malformed llvm.dbg value intrinsic"));
                }
            }
            "label" => {
                record.kind = DebugRecordKind::Label;
                record.label = arg(0);
                if record.label.is_none() {
                    return Err(self.error("malformed llvm.dbg.label intrinsic"));
                }
            }
            "assign" => {
                record.kind = DebugRecordKind::Assign;
                record.location = arg(0);
                record.variable = arg(1);
                record.expression = arg(2);
                record.assign_id = arg(3);
                record.address = arg(4);
                record.address_expression = arg(5);
                if record.location.is_none()
                    || record.variable.is_none()
                    || record.expression.is_none()
                    || record.assign_id.is_none()
                    || record.address.is_none()
                    || record.address_expression.is_none()
                {
                    return Err(self.error("malformed llvm.dbg.assign intrinsic"));
                }
            }
            "addr" => {
                record.kind = DebugRecordKind::Value;
                record.location = arg(0);
                record.variable = arg(1);
                let Some(expression) = arg(2) else {
                    return Err(self.error("malformed llvm.dbg.addr intrinsic"));
                };
                record.expression = Some(self.deref_expression(expression)?);
            }
            _ => return Ok(None),
        }
        Ok(Some(record))
    }

    fn deref_expression(&mut self, expression: MetadataId) -> Result<MetadataId> {
        if let Some(&id) = self.deref_expressions.get(&expression) {
            return Ok(id);
        }
        let elements = match self.module.metadata(expression) {
            Metadata::Debug(node) => match &node.kind {
                DebugKind::Expression { elements } => elements.clone(),
                _ => return Err(self.error("llvm.dbg.addr expression is not a DIExpression")),
            },
            Metadata::Placeholder => {
                let id = self.module.add_metadata(Metadata::Placeholder);
                self.pending_deref_expressions.push((id, expression));
                self.deref_expressions.insert(expression, id);
                return Ok(id);
            }
            _ => return Err(self.error("llvm.dbg.addr expression is not a DIExpression")),
        };
        let id = self.add_deref_expression(elements);
        self.deref_expressions.insert(expression, id);
        Ok(id)
    }

    fn add_deref_expression(&mut self, mut elements: Vec<u64>) -> MetadataId {
        append_deref_expression(&mut elements);
        let id = self
            .module
            .add_metadata(Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: DebugKind::Expression { elements },
            })));
        self.mark_metadata_resolved(id);
        id
    }

    fn finish_pending_deref_expressions(
        &mut self,
        redirects: &FastHashMap<MetadataId, MetadataId>,
    ) -> Result<()> {
        let pending = std::mem::take(&mut self.pending_deref_expressions);
        for (target, source) in pending {
            let source = redirects.get(&source).copied().unwrap_or(source);
            let mut elements = match self.module.metadata(source) {
                Metadata::Debug(node) => match &node.kind {
                    DebugKind::Expression { elements } => elements.clone(),
                    _ => return Err(self.error("llvm.dbg.addr expression is not a DIExpression")),
                },
                _ => return Err(self.error("llvm.dbg.addr expression is not a DIExpression")),
            };
            append_deref_expression(&mut elements);
            *self.module.metadata.get_mut(target) = Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: DebugKind::Expression { elements },
            }));
            self.module.metadata_nodes.push(target);
            self.mark_metadata_resolved(target);
        }
        Ok(())
    }

    /// The end of LLParser::validateEndOfModule's debug checks: every
    /// record's location, then every `!dbg` attachment, must resolve to a
    /// DILocation. A legacy call's attachment counts as an attachment.
    fn check_debug_locations(&mut self) -> Result<()> {
        let records = std::mem::take(&mut self.record_location_spans);
        let legacy = std::mem::take(&mut self.legacy_record_ordinals);
        let attachments = std::mem::take(&mut self.attachment_location_spans);
        let order = std::mem::take(&mut self.body_functions);
        if attachments.is_empty() && records.iter().all(|&span| span == 0) {
            return Ok(());
        }
        let module = &self.module;
        let is_location = |id: Option<MetadataId>| {
            id.is_some_and(|id| matches!(module.metadata(id), Metadata::Location { .. }))
        };
        let at = |message: &str, start: u32| {
            Error::parse_at(
                message,
                Span {
                    start,
                    end: start + 1,
                },
            )
        };
        let mut first_legacy: Option<u32> = None;
        let mut ordinal = 0u32;
        let mut legacy = legacy.iter().copied().peekable();
        'records: for &func in &order {
            let Some(function) = module.functions.try_get(func) else {
                continue;
            };
            for (inst, _) in function.insts.iter() {
                for record in function.inst_metadata.debug_records(inst) {
                    let Some(&entry) = records.get(ordinal as usize) else {
                        break 'records;
                    };
                    let is_legacy = legacy.next_if_eq(&ordinal).is_some();
                    ordinal += 1;
                    if entry == 0 || is_location(record.debug_loc) {
                        continue;
                    }
                    if is_legacy {
                        first_legacy.get_or_insert(entry - 1);
                    } else {
                        return Err(at("invalid debug location", entry - 1));
                    }
                }
            }
        }
        let mut first_attachment: Option<u32> = None;
        let mut next = attachments.iter().copied();
        'attachments: for &func in &order {
            let Some(function) = module.functions.try_get(func) else {
                continue;
            };
            for (inst, _) in function.insts.iter() {
                let Some(location) = function.inst_metadata.debug_loc(inst) else {
                    continue;
                };
                let Some(start) = next.next() else {
                    break 'attachments;
                };
                if !is_location(Some(location)) {
                    first_attachment = Some(start);
                    break 'attachments;
                }
            }
        }
        match [first_legacy, first_attachment].into_iter().flatten().min() {
            Some(start) => Err(at("invalid !dbg metadata", start)),
            None => Ok(()),
        }
    }

    fn parse_debug_record(
        &mut self,
        function: &mut Function,
        name: &str,
        record_span: Span,
    ) -> Result<DebugRecord> {
        if self.saw_debug_intrinsic {
            return Err(Error::parse_at(
                "debug record should not appear in a module containing debug info intrinsics",
                record_span,
            ));
        }
        self.saw_debug_record = true;
        let Some(kind) = name.strip_prefix("dbg_").and_then(DebugRecordKind::parse) else {
            // At the type, after the `#`.
            return Err(Error::parse_at(
                "expected debug record type here",
                Span {
                    start: record_span.start + 1,
                    end: record_span.end,
                },
            ));
        };
        let mut record = DebugRecord::new(kind);
        self.expect_token('(', "Expected '(' here")?;
        if kind == DebugRecordKind::Label {
            record.label = Some(self.parse_node()?);
            self.expect_debug_comma()?;
        } else {
            record.location = Some(self.parse_metadata(Some(function))?);
            self.expect_debug_comma()?;
            record.variable = Some(self.parse_node()?);
            self.expect_debug_comma()?;
            record.expression = Some(self.parse_node()?);
            self.expect_debug_comma()?;
            if kind == DebugRecordKind::Assign {
                record.assign_id = Some(self.parse_node()?);
                self.expect_debug_comma()?;
                record.address = Some(self.parse_metadata(Some(function))?);
                self.expect_debug_comma()?;
                record.address_expression = Some(self.parse_node()?);
                self.expect_debug_comma()?;
            }
        }
        record.debug_loc = Some(self.parse_node()?);
        self.expect_token(')', "Expected ')' here")?;
        Ok(record)
    }

    fn expect_debug_comma(&mut self) -> Result<()> {
        if self.at_punct(',') {
            self.advance();
            Ok(())
        } else {
            Err(self.error("Expected ',' here"))
        }
    }

    fn eat_metadata_comma(&mut self) -> bool {
        if self.at_punct(',') {
            self.advance();
            true
        } else {
            false
        }
    }

    /// Reserves room for what `len` bytes of globals and functions define.
    fn reserve_for(&mut self, len: usize) {
        let module = &mut self.module;
        module.functions.reserve((len / 512).clamp(4, 1 << 20));
        module.constants.reserve((len / 128).clamp(16, 1 << 22));
    }

    /// Makes the definition of `number`, the entry `id`, another name of the
    /// equal node `existing`.
    fn redirect_number(&mut self, number: u32, id: MetadataId, existing: MetadataId) {
        self.metadata_redirects.insert(id, existing);
        self.metadata_slots.set(number, existing);
        if let Some(numbers) = &mut self.redirected_numbers {
            numbers.push((number, id));
        }
    }

    fn metadata_ref(&mut self, number: u32) -> Result<MetadataId> {
        if let Some(id) = self.metadata_slots.get(number) {
            return Ok(id);
        }
        let id = self.module.add_metadata(Metadata::Placeholder);
        self.metadata_slots.set(number, id);
        Ok(id)
    }

    /// The error for a `blockaddress` of a function that has no body.
    fn undefined_block_address(&self) -> Option<Error> {
        let functions = self.forward_block_addresses.iter();
        let (_, first) = functions.min_by_key(|(id, _)| {
            // LLParser's map has the numbers first, then the names.
            let name = self.module.functions[**id].name;
            let (numbered, number, name) = self.forward_reference_order(name);
            (!numbered, number, name)
        })?;
        Some(Error::parse_at(
            "expected function name in blockaddress",
            first.span,
        ))
    }

    /// PerFunctionState::resolveForwardRefBlockAddresses, at the start of the
    /// body of a function.
    fn resolve_forward_block_addresses(&mut self, function: &mut Function) -> Result<()> {
        if self.forward_block_addresses.is_empty() {
            return Ok(());
        }
        let Some(forward) = self
            .current_function
            .and_then(|id| self.forward_block_addresses.remove(&id))
        else {
            return Ok(());
        };
        let mut blocks = forward.blocks;
        blocks.sort_by_cached_key(|block| {
            let name = self.module.name(block.name);
            match name.strip_prefix(crate::function::LOCAL_SLOT_PREFIX) {
                Some(slot) => (
                    false,
                    slot.parse::<u32>().unwrap_or(u32::MAX),
                    String::new(),
                ),
                None => (true, 0, name.to_string()),
            }
        });
        let ty = self.module.types.pointer_in(function.addrspace);
        for forward in blocks {
            self.bind_block_address(function, forward.constant, forward.name, forward.span)?;
            let expected = self.module.constants[forward.constant].ty;
            if expected != ty {
                let name = self.module.name(forward.name);
                let name = match name.starts_with(crate::function::LOCAL_SLOT_PREFIX) {
                    true => "",
                    false => name,
                };
                let types = &self.module.types;
                return Err(Error::parse_at(
                    format!(
                        "'{name}' defined with type '{}' but expected '{}'",
                        llparser_type_string(types, ty),
                        llparser_type_string(types, expected)
                    ),
                    forward.span,
                ));
            }
        }
        // The body has not started: its first block is still to come.
        function.set_entry(None);
        Ok(())
    }

    /// Gives a `blockaddress` its block, a forward reference if the body did
    /// not define it so far.
    fn bind_block_address(
        &mut self,
        function: &mut Function,
        constant: ConstId,
        symbol: Symbol,
        span: Span,
    ) -> Result<()> {
        let found = self.block_ids.get(symbol);
        let target = match found {
            Some(block) => block,
            None => {
                let name = self.module.name(symbol);
                let slot = name.strip_prefix(crate::function::LOCAL_SLOT_PREFIX);
                let value = self.local_lookup(slot.unwrap_or(name), slot.is_some());
                if value.is_some() {
                    return Err(Error::parse_at(NOT_A_BASIC_BLOCK, span));
                }
                self.add_forward_block(function, symbol, span)
            }
        };
        if let ConstKind::BlockAddress { block, .. } = &mut self.module.constants[constant].kind {
            *block = target;
        }
        Ok(())
    }

    /// Resolves what the instruction being read said about blocks of its
    /// function.
    #[inline(always)]
    fn resolve_own_block_addresses(&mut self, function: &mut Function) -> Result<()> {
        if self.own_block_addresses.is_empty() {
            return Ok(());
        }
        self.bind_own_block_addresses(function)
    }

    #[cold]
    fn bind_own_block_addresses(&mut self, function: &mut Function) -> Result<()> {
        // The list keeps its allocation: this can be every instruction.
        let mut addresses = core::mem::take(&mut self.own_block_addresses);
        for (constant, name, span) in addresses.drain(..) {
            self.bind_block_address(function, constant, name, span)?;
        }
        self.own_block_addresses = addresses;
        Ok(())
    }

    fn finish_metadata(&mut self) -> Result<()> {
        if self.module.metadata.is_empty() && self.module.named_metadata.is_empty() {
            return Ok(());
        }
        let redirects = std::mem::take(&mut self.metadata_redirects);
        self.module.apply_metadata_redirects(&redirects);
        self.finish_pending_deref_expressions(&redirects)?;
        let undefined = self
            .metadata_slots
            .iter()
            .filter(|&(_, id)| matches!(self.module.metadata(id), Metadata::Placeholder));
        if let Some((number, _)) = undefined.min_by_key(|&(number, _)| number) {
            let message = format!("use of undefined metadata '!{number}'");
            return Err(match first_use_of_metadata(self.lexer.source, number) {
                Some(span) => Error::parse_at(message, span),
                None => Error::parse(message),
            });
        }
        for (name, nodes) in &self.module.named_metadata {
            for id in nodes {
                if !matches!(
                    self.module.metadata(*id),
                    Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
                ) {
                    return Err(Error::parse(format!(
                        "named metadata `!{}` references a non-node entry",
                        self.module.name(*name)
                    )));
                }
            }
        }

        for (_, function) in self.module.functions.iter() {
            for attachment in function.metadata() {
                if !matches!(
                    self.module.metadata(attachment.node),
                    Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
                ) {
                    return Err(Error::parse(
                        "metadata attachment references a non-node entry",
                    ));
                }
            }
            for inst_id in function.inst_metadata.ids() {
                for node in function.inst_metadata.metadata_nodes(inst_id) {
                    if !matches!(
                        self.module.metadata(node),
                        Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
                    ) {
                        return Err(Error::parse(
                            "metadata attachment references a non-node entry",
                        ));
                    }
                }
            }
        }
        for (_, global) in self.module.globals.iter() {
            for attachment in global.metadata() {
                if !matches!(
                    self.module.metadata(attachment.node),
                    Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
                ) {
                    return Err(Error::parse(
                        "metadata attachment references a non-node entry",
                    ));
                }
            }
        }
        Ok(())
    }

    /// `LLParser::parseComdat`.
    fn parse_comdat(&mut self) -> Result<()> {
        let name = self.take();
        let TokenKind::Comdat(text) = name.kind else {
            return Err(Error::parse_at("expected top-level entity", name.span));
        };
        self.expect_token('=', "expected '=' here")?;
        if self.is_label_start() {
            return Err(self.error("expected comdat type"));
        }
        self.expect_word("comdat", "expected comdat type")?;
        let selection = match self.peek_kind() {
            TokenKind::Ident(word) if !self.is_label_start() => match &**word {
                "any" => Some(ComdatSelection::Any),
                "exactmatch" => Some(ComdatSelection::ExactMatch),
                "largest" => Some(ComdatSelection::Largest),
                "nodeduplicate" => Some(ComdatSelection::NoDeduplicate),
                "samesize" => Some(ComdatSelection::SameSize),
                _ => None,
            },
            _ => None,
        };
        let Some(selection) = selection else {
            return Err(self.error("unknown selection kind"));
        };
        self.advance();
        let symbol = self.module.intern(&text);
        if self.module.add_comdat(symbol, selection).is_none() {
            let message = format!("redefinition of comdat '${text}'");
            return Err(Error::parse_at(message, name.span));
        }
        Ok(())
    }

    /// `LLParser::parseOptionalComdat`, after `comdat`: the comdat of the
    /// global value, whose name is `name`.
    fn parse_comdat_use(&mut self, name: Option<Symbol>, keyword: Span) -> Result<Symbol> {
        let (comdat, span) = if self.eat_punct('(') {
            let TokenKind::Comdat(text) = self.peek_kind() else {
                return Err(self.error("expected comdat variable"));
            };
            let text = text.clone();
            let span = self.peek().span;
            self.advance();
            self.expect_token(')', "expected ')' after comdat var")?;
            (self.module.intern(&text), span)
        } else {
            let name = name.ok_or_else(|| self.error("comdat cannot be unnamed"))?;
            (name, keyword)
        };
        if self.module.comdat_named(comdat).is_none() {
            self.forward_comdats.entry(comdat).or_insert(span);
        }
        Ok(comdat)
    }

    /// The error of `validateEndOfModule` for a comdat that is used and never
    /// defined: the first name.
    fn undefined_comdat(&self) -> Option<Error> {
        let undefined = self
            .forward_comdats
            .iter()
            .filter(|&(&comdat, _)| self.module.comdat_named(comdat).is_none())
            .map(|(&comdat, &span)| (self.module.name(comdat), span));
        let (name, span) = undefined.min_by_key(|&(name, _)| name)?;
        Some(Error::parse_at(
            format!("use of undefined comdat '${name}'"),
            span,
        ))
    }

    /// The struct with this key, or a new one that is still to be defined.
    fn struct_reference(&mut self, key: &str, span: Span) -> TypeId {
        let known = self.module.types.len();
        let ty = self.module.types.named(key);
        if ty as usize == known {
            self.forward_structs.push((ty, span));
        }
        ty
    }

    /// The error of `validateEndOfModule` for a struct that is used and never
    /// defined: the smallest number, or the first name.
    fn undefined_struct(&self) -> Option<Error> {
        let undefined = self
            .forward_structs
            .iter()
            .filter(|&&(ty, _)| !self.module.types.is_defined(ty));
        let number = |&&(ty, _): &&(TypeId, Span)| {
            let name = self.module.types.name(ty).unwrap_or_default();
            name.parse::<u32>().map_or((true, 0), |slot| (false, slot))
        };
        let &(ty, span) = undefined.min_by_key(number)?;
        let name = self.module.types.name(ty).unwrap_or_default();
        Some(Error::parse_at(
            if is_unnamed_struct(name) {
                format!("use of undefined type '%{name}'")
            } else {
                format!("use of undefined type named '{}'", struct_name(name))
            },
            span,
        ))
    }

    /// `LLParser::parseNamedType`.
    fn parse_type_definition(&mut self) -> Result<()> {
        let (name, numeric, name_span) = self.expect_local()?;
        self.expect_token('=', "expected '=' after name")?;
        if !self.eat_ident("type") {
            return Err(self.error(if numeric {
                "expected 'type' after '='"
            } else {
                "expected 'type' after name"
            }));
        }
        let name = struct_token_key(name, numeric);
        let symbol = self.module.intern(&name);
        let entry = self.module.types.lookup_named(&name);
        if self.module.type_alias(symbol).is_some()
            || entry.is_some_and(|id| self.module.types.is_defined(id))
        {
            return Err(Error::parse_at("redefinition of type", name_span));
        }
        if self.eat_ident("opaque") {
            let id = self.module.types.define_named_opaque(&name);
            self.module.register_named_type(id);
            return Ok(());
        }
        let is_bracket = self.at_punct('<') || self.at_punct('{');
        let is_struct = self.at_punct('{')
            || self.at_punct('<') && matches!(self.peek_kind_at(1), TokenKind::Punct('{'));
        if !is_struct && entry.is_some() {
            return Err(Error::parse_at(
                "forward references to non-struct type",
                name_span,
            ));
        }
        let span = self.peek().span;
        // LLParser reads these brackets without parseType: no `*` follows.
        let ty = if is_bracket {
            let start = self.parse_type_start()?;
            self.parse_compound_type(start, false)?
        } else {
            self.parse_type()?
        };
        self.reject_void(ty, span)?;
        match self.module.types.get(ty) {
            Type::Struct {
                fields,
                packed,
                name: None,
            } if is_struct => {
                let (fields, packed) = (fields.clone(), *packed);
                let id = self
                    .module
                    .types
                    .define_named(&name, fields, packed)
                    .map_err(|message| self.error(message))?;
                self.module.register_named_type(id);
                self.struct_definitions.push((id, self.peek().span));
            }
            // Another name of a struct defines nothing in LLParser.
            Type::Struct { .. } => {}
            _ if self.module.types.lookup_named(&name).is_some() => {
                return Err(Error::parse_at(
                    "non-struct types may not be recursive",
                    name_span,
                ));
            }
            _ => self.module.add_type_alias(symbol, ty),
        }
        Ok(())
    }

    fn parse_attribute_group(&mut self, start: Span) -> Result<()> {
        let group = match self.peek_kind() {
            TokenKind::AttrGroup(value) => *value,
            _ => return Err(self.error("expected attribute group id")),
        };
        self.advance();
        self.expect_token('=', "expected '=' here")?;
        self.expect_token('{', "expected '{' here")?;
        let mut attrs = Vec::new();
        self.group_type_keys = Some(Vec::new());
        let mut misplaced = None;
        loop {
            if self.eat_punct('}') {
                if let Some(error) = misplaced {
                    return Err(error);
                }
                break;
            }
            if self.at_eof() {
                return Err(self.error("unterminated attribute group"));
            }
            // LLParser::parseFnAttributeValuePairs with InAttrGrp: a string,
            // or a keyword that names an attribute; anything else ends the
            // group early.
            let attr = match self.peek_kind() {
                TokenKind::Str(_) => self.parse_attribute_token()?,
                TokenKind::AttrGroup(_) => {
                    return Err(self
                        .error("cannot have an attribute group reference in an attribute group"));
                }
                TokenKind::Ident(name) if crate::attrs::is_attribute_keyword(name) => {
                    self.parse_placed_attribute(AttrPlace::Group, &mut misplaced)?
                }
                _ => return Err(self.error("unterminated attribute group")),
            };
            if !attr.0.is_empty() {
                attrs.push(attr);
            }
        }
        let keys = self.group_type_keys.take().unwrap_or_default();
        crate::attrs::upgrade_memory_keywords(&mut attrs);
        let canonical = canonicalize_attribute_group(&attrs);
        if canonical.text.is_empty() {
            return Err(Error::parse_at("attribute group has no attributes", start));
        }
        let attributes = canonical.spans.as_ref().map(|_| std::sync::Arc::new(attrs));
        self.module.push_attr_group_with_parts_and_types(
            group,
            canonical.text,
            canonical.spans,
            attributes,
            keys,
        );
        Ok(())
    }

    fn parse_global(&mut self) -> Result<()> {
        let (name, span, quoted) = self.expect_global()?;
        let symbol = self.definition_symbol(&name, quoted, "global", span)?;
        let unnamed = is_unnamed_symbol(&name, quoted);
        self.expect_token('=', "expected '=' in global variable")?;
        let mut linkage = Linkage::External;
        let mut visibility = Visibility::Default;
        let mut dll_storage = DllStorageClass::None;
        let mut dso_local = false;
        let mut externally_initialized = false;
        let mut addrspace = 0;
        let mut tls_model = ThreadLocal::None;
        let mut unnamed_addr = false;
        let mut local_unnamed_addr = false;
        let mut is_const = false;
        let mut kind = GlobalKind::Variable;
        let mut saw_kind = false;
        let mut comdat = None;
        let mut explicit_declaration = false;
        let mut saw_tls = false;
        while let TokenKind::Ident(text) = self.peek_kind() {
            let text = text.clone();
            if let Some(parsed) = Linkage::parse(&text) {
                if text == "external" || text == "extern_weak" {
                    explicit_declaration = true;
                }
                linkage = parsed;
                self.advance();
                continue;
            }
            if let Some(parsed) = Visibility::parse(&text) {
                visibility = parsed;
                self.advance();
                continue;
            }
            match &*text {
                "dllimport" => {
                    dll_storage = DllStorageClass::Import;
                    self.advance();
                }
                "dllexport" => {
                    dll_storage = DllStorageClass::Export;
                    self.advance();
                }
                "dso_local" | "dso_preemptable" => {
                    dso_local = &*text == "dso_local";
                    self.advance();
                }
                "thread_local" => {
                    if saw_tls {
                        return Err(self.error("expected 'global' or 'constant'"));
                    }
                    saw_tls = true;
                    self.advance();
                    tls_model = ThreadLocal::GeneralDynamic;
                    if self.eat_punct('(') {
                        let model = self.expect_ident()?;
                        tls_model = match model.as_str() {
                            "generaldynamic" => ThreadLocal::GeneralDynamic,
                            "localdynamic" => ThreadLocal::LocalDynamic,
                            "initialexec" => ThreadLocal::InitialExec,
                            "localexec" => ThreadLocal::LocalExec,
                            other => {
                                return Err(self.error(format!("unsupported TLS model `{other}`")));
                            }
                        };
                        self.expect_punct(')')?;
                    }
                }
                "unnamed_addr" => {
                    unnamed_addr = true;
                    self.advance();
                }
                "local_unnamed_addr" => {
                    local_unnamed_addr = true;
                    self.advance();
                }
                "externally_initialized" => {
                    externally_initialized = true;
                    self.advance();
                }
                "addrspace" => {
                    self.advance();
                    addrspace = self.parse_addrspace()?;
                }
                "global" => {
                    is_const = false;
                    saw_kind = true;
                    self.advance();
                    break;
                }
                "constant" => {
                    is_const = true;
                    saw_kind = true;
                    self.advance();
                    break;
                }
                "alias" => {
                    kind = GlobalKind::Alias;
                    saw_kind = true;
                    self.advance();
                    break;
                }
                "ifunc" => {
                    kind = GlobalKind::IFunc;
                    saw_kind = true;
                    self.advance();
                    break;
                }
                _ => break,
            }
        }
        if !saw_kind {
            return Err(self.error("expected 'global' or 'constant'"));
        }
        // LLParser checks these before the type, at the symbol's name.
        if kind == GlobalKind::Alias && !linkage.is_valid_for_alias() {
            return Err(Error::parse_at("invalid linkage type for alias", span));
        }
        check_local_linkage(linkage, visibility, dll_storage, span)?;
        let ty_span = self.peek().span;
        let (ty, init) = if kind.is_alias() {
            let value_ty = self.parse_type()?;
            self.expect_punct(',')?;
            // Constant expressions are self-typed in this position; LLVM omits
            // the pointer type before them.
            // LLParser::parseAliasOrIFunc: only these four keywords may
            // start an aliasee without its type; anything else must be a type.
            let aliasee_span = self.peek().span;
            let aliasee_ty = if ["bitcast", "getelementptr", "addrspacecast", "inttoptr"]
                .iter()
                .any(|keyword| self.at_ident(keyword))
            {
                INVALID_TYPE
            } else {
                self.parse_type()?
            };
            let aliasee = self.parse_constant(aliasee_ty)?;
            match self.module.types.get(self.module.constant(aliasee).ty) {
                Type::Pointer(aspace) => addrspace = *aspace,
                _ => {
                    let message = "An alias or ifunc must have pointer type";
                    return Err(Error::parse_at(message, aliasee_span));
                }
            }
            (value_ty, Some(aliasee))
        } else {
            let ty = self.parse_type()?;
            // LLParser::parseGlobal: a declaration has no initializer.
            let init = if explicit_declaration {
                None
            } else {
                Some(self.parse_constant(ty)?)
            };
            if matches!(
                self.module.types.get(ty),
                Type::Function { .. } | Type::Label | Type::Metadata | Type::Token
            ) {
                return Err(Error::parse_at("invalid type for global variable", ty_span));
            }
            (ty, init)
        };
        let mut align = None;
        let mut section = None;
        let mut partition = None;
        let mut code_model = CodeModel::None;
        let mut no_sanitize_address = false;
        let mut no_sanitize_hwaddress = false;
        let mut sanitize_memtag = false;
        let mut sanitize_address_dyninit = false;
        let mut metadata = Vec::new();
        let mut attr_groups: Vec<u32> = Vec::new();
        let mut inline_attrs: Vec<Attribute> = Vec::new();
        loop {
            // LLParser::parseGlobal: `, property` until there is no comma, and
            // then attributes.
            let unknown_property = "unknown global variable property!";
            let after_comma = self.at_punct(',');
            if after_comma {
                self.advance();
            }
            if kind.is_alias() {
                if !after_comma {
                    break;
                }
                let is_known = match self.peek_kind() {
                    TokenKind::Ident(key) => key == "partition",
                    TokenKind::Meta(_) => kind == GlobalKind::IFunc,
                    _ => false,
                };
                if !is_known {
                    return Err(self.error("unknown alias or ifunc property!"));
                }
            }
            if after_comma && matches!(self.peek_kind(), TokenKind::Meta(_)) {
                let attachment = self.parse_metadata_attachment()?;
                append_metadata_attachment(&mut metadata, attachment);
                continue;
            }
            match self.peek_kind().clone() {
                _ if !after_comma && !self.at_global_attribute() => break,
                TokenKind::Str(_) => {
                    inline_attrs.push(self.parse_attribute_token()?);
                }
                TokenKind::AttrGroup(value) => {
                    self.referenced_attr_groups.insert(value);
                    attr_groups.push(value);
                    self.advance();
                }
                TokenKind::Ident(key) => match &*key {
                    "align" => {
                        self.advance();
                        align = Some(self.parse_alignment()?);
                    }
                    "section" => {
                        self.advance();
                        self.require_string("expected global section string")?;
                        let text = self.expect_rc_string()?;
                        section = Some(Arc::from(canonicalize_section_name(&text).as_ref()));
                    }
                    "partition" => {
                        self.advance();
                        self.require_string("expected partition string")?;
                        let bytes = self.expect_string_bytes()?;
                        partition = Some(Arc::from(decode_name_bytes(&bytes).as_str()));
                    }
                    "code_model" => {
                        self.advance();
                        let model = self.expect_string()?;
                        code_model = CodeModel::parse(&model).ok_or_else(|| {
                            self.error(format!("unsupported global code model `{model}`"))
                        })?;
                    }
                    "no_sanitize_address" => {
                        no_sanitize_address = true;
                        self.advance();
                    }
                    "no_sanitize_hwaddress" => {
                        no_sanitize_hwaddress = true;
                        self.advance();
                    }
                    "sanitize_memtag" => {
                        sanitize_memtag = true;
                        self.advance();
                    }
                    "sanitize_address_dyninit" => {
                        sanitize_address_dyninit = true;
                        self.advance();
                    }
                    "comdat" => {
                        let keyword = self.take().span;
                        comdat =
                            Some(self.parse_comdat_use((!unnamed).then_some(symbol), keyword)?);
                    }
                    _ => return Err(self.error(unknown_property)),
                },
                _ => return Err(self.error(unknown_property)),
            }
        }
        dso_local |= visibility.implies_dso_local();
        if kind == GlobalKind::IFunc {
            tls_model = ThreadLocal::None;
        }
        if let Some((expected, _)) = self.forward_global_types.remove(&symbol)
            && expected != self.module.types.pointer_in(addrspace)
        {
            let what = if kind.is_alias() { "alias" } else { "global" };
            return Err(Error::parse_at(
                format!("forward reference and definition of {what} have different types"),
                ty_span,
            ));
        }
        let global = Global {
            name: symbol,
            kind,
            ty,
            init,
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
            no_sanitize_address,
            no_sanitize_hwaddress,
            sanitize_memtag,
            sanitize_address_dyninit,
            comdat,
            attr_group: attr_groups.first().copied(),
            metadata: (!metadata.is_empty()).then(|| Box::new(metadata)),
        };
        let is_variable = self
            .module
            .global_named(symbol)
            .is_some_and(|id| self.module.globals[id].ty != INVALID_TYPE);
        let is_function = self.module.function_named(symbol).is_some_and(|id| {
            !self.module.functions[id].is_placeholder && !self.implicit_functions.contains_key(&id)
        });
        if is_variable || is_function {
            return Err(Error::parse_at(
                format!("redefinition of global '@{name}'"),
                span,
            ));
        }
        let id = self.module.define_global_or_insert(global);
        if self.record_uses {
            self.define_uses(symbol, UseKey::Global(id));
        }
        if unnamed {
            self.module.mark_unnamed_global(id);
        }
        if !inline_attrs.is_empty() || attr_groups.len() > 1 {
            self.pending_global_attr_groups
                .push((id, attr_groups, inline_attrs));
        }
        Ok(())
    }

    fn parse_function(&mut self, is_declaration: bool) -> Result<()> {
        self.advance();
        // Per-function tables: see `ClearForReuse` (one large function
        // must not make every later small one pay for its size).
        self.local_names.clear_for_reuse();
        self.short_locals.clear_for_reuse();
        self.local_generation = self.local_generation.wrapping_add(1);
        self.slot_locals.clear();
        self.large_slot_locals.clear_for_reuse();
        self.saw_forward_local = false;
        self.forward_locals.clear();
        self.forward_blocks.clear();
        self.block_operand = None;
        self.next_value = 0;
        let mut declaration_metadata = Vec::new();
        if is_declaration {
            while matches!(self.peek_kind(), TokenKind::Meta(_)) {
                let attachment = self.parse_metadata_attachment()?;
                append_metadata_attachment(&mut declaration_metadata, attachment);
            }
        }
        let mut linkage = Linkage::External;
        let mut visibility = Visibility::Default;
        let mut dll_storage = DllStorageClass::None;
        let mut dso_local = false;
        let mut unnamed_addr = false;
        let mut local_unnamed_addr = false;
        let mut calling_conv = 0;
        let mut ret_attrs = Vec::new();
        let mut misplaced_ret_attr = None;
        // LLParser's LinkageLoc: the first token of the function header.
        let linkage_loc = self.peek().span;
        loop {
            let text = match self.peek_kind() {
                TokenKind::Ident(text) => text.clone(),
                TokenKind::Str(_) => {
                    ret_attrs.push(self.parse_attribute_token()?);
                    continue;
                }
                TokenKind::Meta(_) => {
                    return Err(
                        self.error("metadata attachments on a declaration must follow `declare`")
                    );
                }
                _ => break,
            };
            if let Some(parsed) = Linkage::parse(&text) {
                linkage = parsed;
                self.advance();
                continue;
            }
            if let Some(parsed) = Visibility::parse(&text) {
                visibility = parsed;
                self.advance();
                continue;
            }
            match &*text {
                "dllimport" => {
                    dll_storage = DllStorageClass::Import;
                    self.advance();
                }
                "dllexport" => {
                    dll_storage = DllStorageClass::Export;
                    self.advance();
                }
                "dso_local" | "dso_preemptable" => {
                    dso_local = &*text == "dso_local";
                    self.advance();
                }
                "unnamed_addr" => {
                    unnamed_addr = true;
                    self.advance();
                }
                "local_unnamed_addr" => {
                    local_unnamed_addr = true;
                    self.advance();
                }
                "cc" => {
                    self.advance();
                    calling_conv = self.expect_uint32()?;
                }
                "ccc" => {
                    self.advance();
                    calling_conv = 0;
                }
                "riscv_vls_cc" => {
                    self.advance();
                    let vlen = if self.eat_punct('(') {
                        let value = self.expect_uint32()?;
                        self.expect_punct(')')?;
                        value
                    } else {
                        128
                    };
                    calling_conv = crate::riscv_vls_cc_from_vlen(vlen)
                        .ok_or_else(|| self.error("unknown RISC-V ABI VLEN"))?;
                }
                other if crate::parse_calling_conv(other).is_some() => {
                    calling_conv = crate::parse_calling_conv(other).unwrap();
                    self.advance();
                }
                other if is_param_or_return_attr_keyword(other) => {
                    ret_attrs.push(
                        self.parse_placed_attribute(AttrPlace::Return, &mut misplaced_ret_attr)?,
                    );
                }
                _ => break,
            }
        }
        if let Some(error) = misplaced_ret_attr {
            return Err(error);
        }
        crate::attrs::sort_attributes(&mut ret_attrs);
        let ret_span = self.peek().span;
        let ret_ty = self.parse_type_or_void()?;
        let linkage_error = match linkage {
            Linkage::External => None,
            Linkage::ExternWeak => {
                (!is_declaration).then_some("invalid linkage for function definition")
            }
            Linkage::Appending | Linkage::Common => Some("invalid function linkage type"),
            _ => is_declaration.then_some("invalid linkage for function declaration"),
        };
        if let Some(message) = linkage_error {
            return Err(Error::parse_at(message, linkage_loc));
        }
        check_local_linkage(linkage, visibility, dll_storage, linkage_loc)?;
        if !self.module.types.is_return_type(ret_ty) {
            return Err(Error::parse_at("invalid function return type", ret_span));
        }
        if !matches!(self.peek_kind(), TokenKind::Global(_)) {
            return Err(self.error("expected function name"));
        }
        let (name, span, quoted) = self.expect_global()?;
        let symbol = self.definition_symbol(&name, quoted, "function", span)?;
        self.implicit_intrinsics.remove(&symbol);
        self.intrinsic_non_callee.remove(&symbol);
        let unnamed = is_unnamed_symbol(&name, quoted);
        let mut function = if is_declaration {
            Function::new(symbol, 0)
        } else {
            match self.function_shape {
                Some((params, locals, blocks, insts)) => Function::with_capacity(
                    symbol,
                    0,
                    params.clamp(1, 64),
                    locals.clamp(1, 4096),
                    blocks.clamp(1, 256),
                    insts.clamp(1, 4096),
                ),
                None => Function::new(symbol, 0),
            }
        };
        function.addrspace = self.program_address_space();
        function.linkage = linkage;
        function.visibility = visibility;
        function.set_dll_storage(dll_storage);
        function.dso_local = dso_local || visibility.implies_dso_local();
        function.unnamed_addr = unnamed_addr;
        function.local_unnamed_addr = local_unnamed_addr;
        function.calling_conv = calling_conv;
        function.is_declaration = is_declaration;
        function.ret_attrs = into_attributes(ret_attrs);
        function.set_metadata(declaration_metadata);
        self.expect_punct('(')?;
        let mut param_types = Vec::new();
        let mut varargs = false;
        // LLParser::parseArgumentList's CurValID, for declarations too.
        let mut next_arg_id = 0u32;
        let mut declared_names = FastHashSet::default();
        let mut redefined_argument = None;
        if !self.at_punct(')') {
            loop {
                if self.eat_ellipsis() {
                    varargs = true;
                    break;
                }
                let type_loc = self.peek().span;
                let ty = self.parse_type()?;
                let param_attrs = into_attributes(self.parse_param_attrs()?);
                let param_name = match self.peek_kind() {
                    TokenKind::Local(name) => {
                        let name = name.clone();
                        let numeric = self.peek().numeric;
                        self.advance();
                        Some((name, numeric))
                    }
                    _ => None,
                };
                match &param_name {
                    Some((name, true)) => {
                        if let Ok(id) = name.parse::<u32>() {
                            if id < next_arg_id {
                                return Err(Error::parse_at(
                                    format!(
                                        "argument expected to be numbered '%{next_arg_id}' or greater"
                                    ),
                                    type_loc,
                                ));
                            }
                            // C++'s unsigned wraps.
                            next_arg_id = id.wrapping_add(1);
                        }
                    }
                    Some(_) => {}
                    None => next_arg_id = next_arg_id.wrapping_add(1),
                }
                self.check_argument_type(ty, type_loc)?;
                let mut declared_name = None;
                let (local_symbol, local_key) = if is_declaration {
                    let is_named = matches!(&param_name, Some((name, false)) if !name.is_empty());
                    let name = param_name.map(|(name, _)| self.module.intern(&name));
                    declared_name = name.filter(|_| is_named);
                    (name, None)
                } else {
                    let (symbol, name, numeric) = self.local_symbol(param_name)?;
                    (Some(symbol), Some((name, numeric)))
                };
                let local_id = function.add_param(local_symbol, ty, param_attrs);
                let is_redefinition = match local_key {
                    Some((name, numeric)) => {
                        if numeric {
                            function.set_local_name_is_slot(local_id, true);
                        }
                        self.local_bind(name, numeric, local_id).is_some()
                    }
                    None => declared_name.is_some_and(|name| !declared_names.insert(name)),
                };
                if is_redefinition && redefined_argument.is_none() {
                    redefined_argument = local_symbol.map(|name| (name, type_loc));
                }
                param_types.push(ty);
                if !self.eat_punct(',') {
                    break;
                }
            }
        }
        // parseArgumentList's message, after an argument or the ellipsis.
        if !self.eat_punct(')') {
            return Err(self.error("expected ')' at end of argument list"));
        }
        function.ty = self.module.types.function(ret_ty, param_types, varargs);
        let mut function_attrs = Vec::new();
        let builtin = self.parse_trailing_attrs(
            &mut function,
            (!unnamed).then_some(symbol),
            &mut function_attrs,
        )?;
        if let Some(span) = builtin {
            return Err(Error::parse_at(
                "'builtin' attribute not valid on function",
                span,
            ));
        }
        self.record_function_header_uses(&function)?;
        if self.record_uses {
            let id = self.module.reserve_function(symbol);
            self.define_uses(symbol, UseKey::Function(id));
        }
        crate::attrs::upgrade_memory_keywords(&mut function_attrs);
        if let Some(index) = function_attrs
            .iter()
            .position(|attr| attr.0 == "local_unnamed_addr")
        {
            function_attrs.remove(index);
            function.local_unnamed_addr = true;
        }
        if let Some(index) = function_attrs
            .iter()
            .position(|attr| attr.0 == "unnamed_addr")
        {
            function_attrs.remove(index);
            function.unnamed_addr = true;
        }
        let mut align = None;
        function_attrs.retain(|attr| {
            if let Some(value) = attr.0.strip_prefix("align ") {
                align = value.trim().parse().ok();
                false
            } else {
                true
            }
        });
        if let Some(value) = align {
            function.set_align(Some(value));
        }
        function.attrs = into_attributes(function_attrs);
        // LLParser::parseFunctionHeader, before it looks up the name.
        if function.param_count() > 0
            && function
                .param_attrs(0)
                .iter()
                .any(|attr| attr.0.trim().split(['(', ' ']).next() == Some("sret"))
            && !self.module.types.get(ret_ty).is_void()
        {
            return Err(Error::parse_at(
                "functions with 'sret' argument must return void",
                ret_span,
            ));
        }
        let fn_pointer_ty = self.module.types.pointer_in(function.addrspace);
        if let Some((first, first_span)) = self.forward_global_types.remove(&symbol)
            && first != fn_pointer_ty
        {
            let expected = self.module.types.display(fn_pointer_ty);
            let first = self.module.types.display(first);
            let name = self.global_display_name(symbol);
            return Err(if self.module.name(symbol).starts_with('\0') {
                Error::parse_at(
                    format!(
                        "type of definition and forward reference of '@{name}' disagree: \
                         expected '{expected}' but was '{first}'"
                    ),
                    span,
                )
            } else {
                Error::parse_at(
                    format!(
                        "invalid forward reference to function '{name}' with wrong type: \
                         expected '{expected}' but was '{first}'"
                    ),
                    first_span,
                )
            });
        }
        let function_id = self.module.reserve_function(symbol);
        self.implicit_functions.remove(&function_id);
        if !self.module.functions[function_id].is_placeholder {
            return Err(Error::parse_at(
                format!("invalid redefinition of function '{name}'"),
                span,
            ));
        }
        if let Some(global) = self.module.global_named(symbol)
            && self.module.types.is_valid(self.module.globals[global].ty)
        {
            return Err(Error::parse_at(
                format!("redefinition of function '@{name}'"),
                span,
            ));
        }
        if let Some((name, type_loc)) = redefined_argument {
            return Err(Error::parse_at(
                format!("redefinition of argument '%{}'", self.module.name(name)),
                type_loc,
            ));
        }
        if is_declaration {
            if let Some(forward) = self.forward_block_addresses.get(&function_id) {
                return Err(Error::parse_at(BLOCK_ADDRESS_OF_DECLARATION, forward.span));
            }
        } else {
            self.expect_punct('{')?;
            self.current_function = Some(function_id);
            self.module.functions[function_id].addrspace = function.addrspace;
            self.body_functions.push(function_id);
            let result = self.parse_body(&mut function);
            self.current_function = None;
            result?;
            self.check_undefined_values(&function)?;
        }
        if self.saw_forward_local {
            crate::module::resolve_local_operand_types(&mut function, &self.module.types);
        }
        let id = function_id;
        if std::mem::take(&mut self.has_attr_list)
            || match function.attrs.as_slice() {
                [] => false,
                [attr] => !attr.0.starts_with('#'),
                _ => true,
            }
        {
            self.pending_attr_lists.push(id);
        }
        if !function.is_declaration {
            self.function_shape = Some((
                function.param_count(),
                function.locals.len(),
                function.blocks.len(),
                function.insts.len(),
            ));
            function.shrink_to_fit();
        }
        self.module.define_function(id, function);
        if unnamed {
            self.module.mark_unnamed_function(id);
        }
        Ok(())
    }

    fn parse_param_attrs(&mut self) -> Result<Vec<Attribute>> {
        // parseOptionalParamOrReturnAttrs takes no attribute group
        // reference: `#0` ends the list.
        let starts_attribute = match self.peek_kind() {
            TokenKind::Ident(text) => is_param_or_return_attr_keyword(text),
            TokenKind::Str(_) => true,
            _ => false,
        };
        if !starts_attribute {
            return Ok(Vec::new());
        }
        let mut attrs = Vec::with_capacity(4);
        let mut misplaced = None;
        loop {
            match self.peek_kind() {
                TokenKind::Ident(text) if is_param_or_return_attr_keyword(text) => {
                    attrs.push(self.parse_placed_attribute(AttrPlace::Parameter, &mut misplaced)?);
                }
                TokenKind::Str(_) => {
                    attrs.push(self.parse_attribute_token()?);
                }
                _ => {
                    crate::attrs::sort_attributes(&mut attrs);
                    return misplaced.map_or(Ok(attrs), Err);
                }
            }
        }
    }

    /// Whether an attribute of a global starts here: LLParser reads them after
    /// the properties, without a comma.
    fn at_global_attribute(&self) -> bool {
        match self.peek_kind() {
            TokenKind::Str(_) | TokenKind::AttrGroup(_) => true,
            TokenKind::Ident(text) => crate::attrs::is_attribute_keyword(text),
            _ => false,
        }
    }

    /// parseFnAttributeValuePairs and the clauses after it. Returns where a
    /// `builtin` was written (C++'s BuiltinLoc).
    fn parse_trailing_attrs(
        &mut self,
        function: &mut Function,
        name: Option<Symbol>,
        attrs: &mut Vec<Attribute>,
    ) -> Result<Option<Span>> {
        let stop_at_brace = !function.is_declaration;
        // parseFnAttributeValuePairs reports a misplaced attribute when its
        // list ends, at the first token that is not an attribute.
        let mut misplaced = None;
        let mut builtin = None;
        // After the section and the clauses like it, `align` is no attribute.
        let mut after_list = false;
        loop {
            let in_list = match self.peek_kind() {
                TokenKind::AttrGroup(_) | TokenKind::Str(_) => true,
                TokenKind::Ident(text) => crate::attrs::is_attribute_keyword(text),
                _ => false,
            };
            if !in_list && let Some(error) = misplaced.take() {
                return Err(error);
            }
            if stop_at_brace && self.at_punct('{') {
                return Ok(builtin);
            }
            if self.at_eof() {
                return Ok(builtin);
            }
            match self.peek_kind().clone() {
                TokenKind::AttrGroup(value) => {
                    self.advance();
                    self.referenced_attr_groups.insert(value);
                    attrs.push(group_reference_attribute(value));
                }
                TokenKind::Str(_) => attrs.push(self.parse_attribute_token()?),
                TokenKind::Ident(text) => {
                    if crate::attrs::is_attribute_keyword(&text)
                        && !(after_list && &*text == "align")
                    {
                        if &*text == "builtin" {
                            builtin = Some(self.peek().span);
                        }
                        attrs.push(
                            self.parse_placed_attribute(AttrPlace::Function, &mut misplaced)?,
                        );
                    } else {
                        after_list |= matches!(&*text, "section" | "partition" | "comdat");
                        match &*text {
                            "personality" => {
                                self.advance();
                                let ty = self.parse_type()?;
                                let value = if let TokenKind::Global(_) = self.peek_kind() {
                                    let (name, span, quoted) = self.expect_global()?;
                                    let symbol = self.reference_symbol(&name, quoted, span)?;
                                    self.check_global_reference(symbol, ty, span)?;
                                    if let Some(id) = self.module.global_named(symbol)
                                        && self.module.types.is_valid(self.module.globals[id].ty)
                                    {
                                        Operand::global(ty, id)
                                    } else if let Some(id) = self.module.function_named(symbol) {
                                        Operand::function(ty, id)
                                    } else {
                                        Operand::function(
                                            ty,
                                            self.module.function_or_insert(symbol),
                                        )
                                    }
                                } else {
                                    self.parse_value_inner(function, ty)?
                                };
                                function.set_personality(Some(value));
                            }
                            "section" => {
                                self.advance();
                                function.set_section(Some(self.expect_rc_string()?));
                            }
                            "partition" => {
                                self.advance();
                                let bytes = self.expect_string_bytes()?;
                                let partition = decode_name_bytes(&bytes);
                                function.set_partition(Some(Arc::from(partition)));
                            }
                            "gc" => {
                                self.advance();
                                function.set_gc(Some(self.expect_string()?));
                            }
                            "prefix" => {
                                self.advance();
                                let ty = self.parse_type()?;
                                let value = self.parse_value_inner(function, ty)?;
                                function.set_prefix(Some(value));
                            }
                            "prologue" => {
                                self.advance();
                                let ty = self.parse_type()?;
                                let value = self.parse_value_inner(function, ty)?;
                                function.set_prologue(Some(value));
                            }
                            "align" => {
                                self.advance();
                                let value = self.parse_alignment()?;
                                function.set_align(Some(value));
                            }
                            "prefalign" => {
                                self.advance();
                                let span = self.peek().span;
                                self.expect_token('(', "expected '('")?;
                                let value = self.expect_uint64()?;
                                self.expect_token(')', "expected ')'")?;
                                let value = check_alignment(value, span)?;
                                function.set_preferred_align(Some(value));
                            }
                            "addrspace" => {
                                self.advance();
                                function.addrspace = self.parse_addrspace()?;
                                self.explicit_function_addrspaces.insert(function.name);
                            }
                            "unnamed_addr" | "local_unnamed_addr" => {
                                attrs.push(Attribute(text.to_string()));
                                self.advance();
                            }
                            "comdat" => {
                                let keyword = self.take().span;
                                let comdat = self.parse_comdat_use(name, keyword)?;
                                function.set_comdat(Some(comdat));
                            }
                            // parseFnAttributeValuePairs stops at a keyword that
                            // is no attribute, as at the tokens below.
                            _ if function.is_declaration => return Ok(builtin),
                            _ => return Err(self.error("expected '{' in function body")),
                        }
                    }
                }
                // What ends a declaration is for the top-level loop.
                _ if function.is_declaration => return Ok(builtin),
                TokenKind::Punct(',') if matches!(self.peek_kind_at(1), TokenKind::Meta(_)) => {
                    self.advance();
                    let attachment = self.parse_metadata_attachment()?;
                    // Copying the list for each attachment was quadratic:
                    // 16,000 attachments took 5.9 s.
                    function.push_metadata(attachment);
                }
                TokenKind::Meta(_) => {
                    let attachment = self.parse_metadata_attachment()?;
                    function.push_metadata(attachment);
                }
                // parseFnAttributeValuePairs stops here; then parseDefine
                // wants the body.
                _ => return Err(self.error("expected '{' in function body")),
            }
        }
    }

    /// Parses a keyword attribute in an attribute list at `place`. LLParser
    /// reports a misplaced attribute once the list ends, and a later one
    /// replaces an earlier one, so the error waits in `misplaced`.
    fn parse_placed_attribute(
        &mut self,
        place: AttrPlace,
        misplaced: &mut Option<Error>,
    ) -> Result<Attribute> {
        let span = self.peek().span;
        let error = match self.peek_kind() {
            TokenKind::Ident(name) => attribute_placement_error(name, place, span),
            _ => None,
        };
        let attr = self.parse_attribute(place == AttrPlace::Group)?;
        if error.is_some() {
            *misplaced = error;
        }
        Ok(attr)
    }

    fn parse_attribute_token(&mut self) -> Result<Attribute> {
        let token = self.take();
        match token.kind {
            TokenKind::AttrGroup(value) => Ok(group_reference_attribute(value)),
            TokenKind::Str(key) => {
                if self.eat_punct('=') {
                    let value_token = self.take();
                    let value = match value_token.kind {
                        TokenKind::Str(bytes) => bytes,
                        _ => {
                            return Err(Error::parse_at(
                                "expected string constant",
                                value_token.span,
                            ));
                        }
                    };
                    let mut text = String::with_capacity(key.len() + value.len() + 8);
                    write_quoted_bytes(&mut text, &key);
                    text.push('=');
                    write_quoted_bytes(&mut text, &value);
                    Ok(Attribute(text))
                } else {
                    let mut text = String::with_capacity(key.len() + 2);
                    write_quoted_bytes(&mut text, &key);
                    Ok(Attribute(text))
                }
            }
            _ => Err(Error::parse_at("expected an attribute", token.span)),
        }
    }

    fn parse_attribute(&mut self, in_group: bool) -> Result<Attribute> {
        let name = match self.peek_kind() {
            TokenKind::Ident(text) => text.clone(),
            other => return Err(self.error(format!("expected an identifier, found {other:?}"))),
        };
        self.advance();
        if matches!(name.as_ref(), "allocsize" | "vscale_range") {
            let is_allocsize = name == "allocsize";
            let (first, second) = self.parse_attribute_pair(is_allocsize)?;
            let mut text = String::with_capacity(24);
            text.push_str(&name);
            text.push('(');
            write_u64(&mut text, u64::from(first));
            let second = if is_allocsize {
                second.filter(|value| *value != u32::MAX)
            } else {
                Some(second.unwrap_or(first))
            };
            if let Some(second) = second {
                text.push(',');
                write_u64(&mut text, u64::from(second));
            }
            text.push(')');
            return Ok(Attribute(text));
        }
        if name.as_ref() == "range" {
            return self.parse_range_attribute();
        }
        if name.as_ref() == "initializes" {
            return self.parse_initializes_attribute();
        }
        if name.as_ref() == "allockind" {
            // LLParser::parseAllocKind: the names are checked here, their
            // combination by the verifier.
            if !self.eat_punct('(') {
                return Err(self.error("expected '('"));
            }
            let kind_span = self.peek().span;
            let TokenKind::Str(bytes) = self.peek_kind().clone() else {
                return Err(Error::parse_at("expected allockind value", kind_span));
            };
            self.advance();
            let names = String::from_utf8_lossy(&bytes);
            let mut mask = 0;
            for kind in names.split(',') {
                mask |= crate::attrs::allockind_bit(kind).ok_or_else(|| {
                    Error::parse_at(format!("unknown allockind {kind}"), kind_span)
                })?;
            }
            if !self.eat_punct(')') {
                return Err(self.error("expected ')'"));
            }
            if mask == 0 {
                return Err(Error::parse_at("expected allockind value", kind_span));
            }
            return Ok(Attribute(crate::attrs::allockind_text(mask)));
        }
        if name.as_ref() == "memory" {
            let mut text = String::with_capacity(name.len() + 16);
            text.push_str(&name);
            self.parse_memory_args(&mut text)?;
            return Ok(Attribute(text));
        }
        if is_type_attribute(name.as_ref()) {
            if !self.at_punct('(') {
                return Err(self.error("expected '('"));
            }
            self.expect_punct('(')?;
            let ty = self.parse_type()?;
            self.expect_punct(')')?;
            let attr = self.module.type_attribute(&name, ty);
            if let Some(keys) = &mut self.group_type_keys {
                keys.push(attr.0[name.len() + 1..attr.0.len() - 1].to_string());
            }
            return Ok(attr);
        }
        if name.as_ref() == "nocapture" {
            return Ok(Attribute(crate::attrs::captures_text(0, 0)));
        }
        if in_group && matches!(name.as_ref(), "align" | "alignstack") {
            return self.parse_group_alignment(name.as_ref());
        }
        // LLParser::parseEnumAttribute: these take an argument list with a
        // grammar of their own. Any other attribute leaves a following `(`
        // to its caller, so a list never runs into the rest of the file.
        let parse_args = |parser: &mut Self, args: fn(&mut Self, &mut String) -> Result<()>| {
            let mut text = String::with_capacity(name.len() + 16);
            text.push_str(&name);
            args(parser, &mut text).map(|()| Attribute(text))
        };
        match name.as_ref() {
            "denormal_fpenv" => return parse_args(self, Self::parse_denormal_fpenv_args),
            "nofpclass" => return parse_args(self, Self::parse_nofpclass_args),
            "captures" => return parse_args(self, Self::parse_captures_args),
            "dereferenceable" | "dereferenceable_or_null" => {
                return parse_args(self, Self::parse_attr_bytes_args);
            }
            "dead_on_return" if self.at_punct('(') => {
                return parse_args(self, Self::parse_attr_bytes_args);
            }
            "uwtable" if self.at_punct('(') => return parse_args(self, Self::parse_uwtable_args),
            "alignstack" => return parse_args(self, Self::parse_stack_alignment_args),
            "align" if self.at_punct('(') => {
                let value = self.parse_alignment_args()?;
                return Ok(alignment_attribute(value));
            }
            _ => {}
        }
        if name.as_ref() == "align" {
            return self.parse_alignment().map(alignment_attribute);
        }
        Ok(Attribute(name.into_owned()))
    }

    /// `parseToken(ch, message)`.
    fn expect_token(&mut self, ch: char, message: &str) -> Result<()> {
        if !self.at_punct(ch) {
            return Err(self.error(message));
        }
        self.advance();
        Ok(())
    }

    /// An APSInt token in an attribute's arguments: [`apsint`].
    fn take_attr_apsint(&mut self) -> Result<(u128, bool, u32)> {
        let Some(value) = apsint(self.peek()) else {
            return Err(self.error("expected integer"));
        };
        self.advance();
        Ok(value)
    }

    /// LLParser::parseRangeAttr, after the keyword.
    fn parse_range_attribute(&mut self) -> Result<Attribute> {
        self.expect_token('(', "expected '('")?;
        let type_span = self.peek().span;
        let ty = self.parse_type()?;
        let &Type::Int(width) = self.module.types.get(ty) else {
            return Err(Error::parse_at(
                "the range must have integer type!",
                type_span,
            ));
        };
        let bound = |parser: &mut Self| {
            let span = parser.peek().span;
            let (value, signed, bits) = parser.take_attr_apsint()?;
            if width > 128 && (bits > 128 || !signed && value > i128::MAX as u128) {
                return Err(Error::parse_at(
                    "bounds of a constant range wider than 128 bits are not supported",
                    span,
                ));
            }
            if bits > width {
                return Err(Error::parse_at(
                    "integer is too large for the bit width of specified type",
                    span,
                ));
            }
            Ok(signed_in(width, value as i128))
        };
        let lower = bound(self)?;
        self.expect_token(',', "expected ','")?;
        let upper = bound(self)?;
        if lower == upper && lower != 0 {
            return Err(self.error("the range represent the empty set but limits aren't 0!"));
        }
        self.expect_token(')', "expected ')'")?;
        Ok(Attribute(range_text(width, lower, upper)))
    }

    /// LLParser::parseInitializesAttr, after the keyword.
    fn parse_initializes_attribute(&mut self) -> Result<Attribute> {
        self.expect_token('(', "expected '('")?;
        let mut text = String::with_capacity(48);
        text.push_str("initializes(");
        // ConstantRangeList::isOrderedRanges.
        let mut ordered = true;
        let mut previous_upper = None;
        loop {
            self.expect_token('(', "expected '('")?;
            let bound = |parser: &mut Self| {
                let span = parser.peek().span;
                let (value, _, bits) = parser.take_attr_apsint()?;
                // C++ asserts on an integer wider than 64 bits.
                if bits > 64 {
                    return Err(Error::parse_at(
                        "attribute integer does not fit in 64 bits",
                        span,
                    ));
                }
                Ok(value as u64 as i64)
            };
            let lower = bound(self)?;
            self.expect_token(',', "expected ','")?;
            let upper = bound(self)?;
            if lower == upper {
                return Err(self.error("the range should not represent the full or empty set!"));
            }
            self.expect_token(')', "expected ')'")?;
            ordered &= lower < upper && previous_upper.is_none_or(|previous| lower > previous);
            if previous_upper.replace(upper).is_some() {
                text.push_str(", ");
            }
            text.push('(');
            write_i128(&mut text, i128::from(lower));
            text.push_str(", ");
            write_i128(&mut text, i128::from(upper));
            text.push(')');
            if !self.at_punct(',') {
                break;
            }
            self.advance();
        }
        self.expect_token(')', "expected ')'")?;
        if !ordered {
            return Err(self.error("Invalid (unordered or overlapping) range list"));
        }
        text.push(')');
        Ok(Attribute(text))
    }

    /// The arguments of LLParser::parseAllocSizeArguments, which must differ,
    /// or of parseVScaleRangeArguments.
    fn parse_attribute_pair(&mut self, must_differ: bool) -> Result<(u32, Option<u32>)> {
        self.expect_token('(', "expected '('")?;
        let (first, _) = self.take_attr_u32()?;
        let mut second = None;
        if self.at_punct(',') {
            self.advance();
            let (value, span) = self.take_attr_u32()?;
            if must_differ && value == first {
                return Err(Error::parse_at(
                    "'allocsize' indices can't refer to the same parameter",
                    span,
                ));
            }
            second = Some(value);
        }
        self.expect_token(')', "expected ')'")?;
        Ok((first, second))
    }

    /// LLParser::parseUInt32 in an attribute's arguments.
    fn take_attr_u32(&mut self) -> Result<(u32, Span)> {
        let span = self.peek().span;
        let Some((value, false, _)) = apsint(self.peek()) else {
            return Err(self.error("expected integer"));
        };
        self.advance();
        let value = u32::try_from(value)
            .map_err(|_| Error::parse_at("expected 32-bit integer (too large)", span))?;
        Ok((value, span))
    }

    // The argument lists of LLParser::parseEnumAttribute, whose text in the
    // spelling of push_attr_arg the printer and the bitcode writer read.

    /// Whether the next token is one of `words`.
    fn at_attr_word(&self, words: &[&str]) -> bool {
        matches!(self.peek_kind(), TokenKind::Ident(word) if words.contains(&&**word))
    }

    /// Appends the next token to `text` and consumes it.
    fn take_attr_arg(&mut self, text: &mut String) {
        let token = self.take();
        push_attr_arg(text, &token.kind);
    }

    /// `parseToken(ch, message)`: the message points at the token found.
    fn expect_attr_punct(&mut self, ch: char, message: &str, text: &mut String) -> Result<()> {
        if !self.at_punct(ch) {
            return Err(self.error(message));
        }
        self.take_attr_arg(text);
        Ok(())
    }

    /// `parseUInt64`, with getLimitedValue's clamp; returns the value and
    /// where it was.
    fn take_attr_u64(&mut self, text: &mut String) -> Result<(u64, Span)> {
        let token = self.peek();
        let Some((value, false, _)) = apsint(token) else {
            return Err(self.error("expected integer"));
        };
        let value = u64::try_from(value).unwrap_or(u64::MAX);
        let span = token.span;
        self.advance();
        write_u64(text, value);
        Ok((value, span))
    }

    /// LLParser::parseMemoryAttr.
    fn parse_memory_args(&mut self, text: &mut String) -> Result<()> {
        const TARGET_LOCATIONS: &[&str] = &["target_mem0", "target_mem1"];
        const LOCATIONS: &[&str] = &["argmem", "inaccessiblemem", "errnomem"];
        const ACCESS_KINDS: &[&str] = &["none", "read", "write", "readwrite"];
        self.expect_attr_punct('(', "expected '('", text)?;
        let mut has_location = false;
        let mut has_target_location = false;
        loop {
            let is_target = self.at_attr_word(TARGET_LOCATIONS);
            let is_all_targets = self.at_attr_word(&["target_mem"]);
            let is_location = is_target || is_all_targets || self.at_attr_word(LOCATIONS);
            if is_location {
                self.take_attr_arg(text);
                self.expect_attr_punct(':', "expected ':' after location", text)?;
            }
            if !self.at_attr_word(ACCESS_KINDS) {
                return Err(self.error(if is_location {
                    "expected access kind (none, read, write, readwrite)"
                } else {
                    "expected memory location (argmem, inaccessiblemem, errnomem) \
                     or access kind (none, read, write, readwrite)"
                }));
            }
            self.take_attr_arg(text);
            has_target_location |= is_target;
            if is_all_targets && has_target_location {
                return Err(self.error("target memory default access kind must be specified first"));
            }
            if has_location && !is_location {
                return Err(self.error("default access kind must be specified first"));
            }
            has_location |= is_location;
            if !self.at_punct(',') {
                return self.expect_attr_punct(')', "unterminated memory attribute", text);
            }
            self.take_attr_arg(text);
        }
    }

    /// LLParser::parseDenormalFPEnvAttr.
    fn parse_denormal_fpenv_args(&mut self, text: &mut String) -> Result<()> {
        self.expect_attr_punct('(', "expected '('", text)?;
        let mut has_default = false;
        if !self.at_lexer_type() {
            self.parse_denormal_fpenv_entry(text)?;
            has_default = true;
        }
        let has_comma = self.at_punct(',');
        if has_comma {
            self.take_attr_arg(text);
        }
        if self.at_lexer_type() {
            if has_default && !has_comma {
                return Err(self.error("expected ',' before float:"));
            }
            let ty = self.parse_type()?;
            if !matches!(self.module.types.get(ty), Type::Float(FloatKind::Float)) {
                return Err(self.error("expected float:"));
            }
            push_attr_arg(text, &TokenKind::Ident(Cow::Borrowed("float")));
            self.expect_attr_punct(':', "expected ':' before float denormal_fpenv", text)?;
            self.parse_denormal_fpenv_entry(text)?;
        }
        self.expect_attr_punct(')', "unterminated denormal_fpenv", text)
    }

    /// LLParser::parseDenormalFPEnvEntry: a mode, or two joined by `|`.
    fn parse_denormal_fpenv_entry(&mut self, text: &mut String) -> Result<()> {
        const KINDS: &[&str] = &["ieee", "preservesign", "positivezero", "dynamic"];
        const EXPECTED: &str =
            "expected denormal behavior kind (ieee, preservesign, positivezero, dynamic)";
        if !self.at_attr_word(KINDS) {
            return Err(self.error(EXPECTED));
        }
        self.take_attr_arg(text);
        if self.at_punct('|') {
            self.take_attr_arg(text);
            if !self.at_attr_word(KINDS) {
                return Err(self.error(EXPECTED));
            }
            self.take_attr_arg(text);
        }
        Ok(())
    }

    /// Whether the next token is one LLLexer returns as `lltok::Type`: a
    /// primitive type keyword or an integer type.
    fn at_lexer_type(&mut self) -> bool {
        let TokenKind::Ident(word) = self.peek_kind() else {
            return false;
        };
        matches!(
            &**word,
            "void"
                | "half"
                | "bfloat"
                | "float"
                | "double"
                | "x86_fp80"
                | "fp128"
                | "ppc_fp128"
                | "label"
                | "metadata"
                | "x86_amx"
                | "token"
                | "ptr"
        ) || word
            .strip_prefix('i')
            .is_some_and(|bits| !bits.is_empty() && bits.bytes().all(|byte| byte.is_ascii_digit()))
    }

    /// LLParser::parseNoFPClassAttr: test names, or one mask.
    fn parse_nofpclass_args(&mut self, text: &mut String) -> Result<()> {
        const TESTS: &[&str] = &[
            "all", "nan", "snan", "qnan", "inf", "ninf", "pinf", "norm", "nnorm", "pnorm", "sub",
            "nsub", "psub", "zero", "nzero", "pzero",
        ];
        /// fcAllFlags.
        const ALL_FLAGS: u64 = 0x3ff;
        self.expect_attr_punct('(', "expected '('", text)?;
        let open = text.len();
        let mut seen_test = false;
        // C++ prints the classes of the mask, whatever was written.
        let set_names = |text: &mut String, mask: u64| {
            text.truncate(open);
            text.push_str(&crate::attrs::fp_class_names(mask));
            text.push(')');
        };
        loop {
            if self.at_attr_word(TESTS) {
                seen_test = true;
            } else if !seen_test && matches!(apsint(self.peek()), Some((_, false, _))) {
                let (value, _) = self.take_attr_u64(text)?;
                if value == 0 || value & !ALL_FLAGS != 0 {
                    return Err(self.error("invalid mask value for 'nofpclass'"));
                }
                self.expect_attr_punct(')', "expected ')'", text)?;
                set_names(text, value);
                return Ok(());
            } else {
                return Err(self.error("expected nofpclass test mask"));
            }
            self.take_attr_arg(text);
            if self.at_punct(')') {
                let mask = text[open..]
                    .split_whitespace()
                    .filter_map(crate::attrs::fp_class_mask)
                    .fold(0, |mask, class| mask | class);
                self.take_attr_arg(text);
                set_names(text, mask);
                return Ok(());
            }
        }
    }

    /// LLParser::parseCapturesAttr.
    fn parse_captures_args(&mut self, text: &mut String) -> Result<()> {
        const COMPONENTS: &[&str] = &[
            "address_is_null",
            "address",
            "provenance",
            "read_provenance",
        ];
        const NONE_WITH_OTHER: &str = "cannot use 'none' with other component";
        self.expect_attr_punct('(', "expected '('", text)?;
        let mut seen_ret = false;
        // capturesNothing(*Current) and SeenComponent.
        let mut captures_nothing = true;
        let mut seen_component = false;
        loop {
            if self.at_attr_word(&["ret"]) {
                self.take_attr_arg(text);
                self.expect_attr_punct(':', "expected ':'", text)?;
                if seen_ret {
                    return Err(self.error("duplicate 'ret' location"));
                }
                seen_ret = true;
                captures_nothing = true;
                seen_component = false;
            }
            if self.at_attr_word(&["none"]) {
                self.take_attr_arg(text);
                if seen_component {
                    return Err(self.error(NONE_WITH_OTHER));
                }
                captures_nothing = true;
            } else {
                if seen_component && captures_nothing {
                    return Err(self.error(NONE_WITH_OTHER));
                }
                if !self.at_attr_word(COMPONENTS) {
                    return Err(self.error(
                        "expected one of 'none', 'address', 'address_is_null', 'provenance' or \
                         'read_provenance'",
                    ));
                }
                self.take_attr_arg(text);
                captures_nothing = false;
            }
            seen_component = true;
            if self.at_punct(')') {
                self.take_attr_arg(text);
                // C++ keeps the components, not how they were written.
                if let Some((other, ret)) = crate::attrs::parse_captures(text) {
                    *text = crate::attrs::captures_text(other, ret);
                }
                return Ok(());
            }
            self.expect_attr_punct(',', "expected ',' or ')'", text)?;
        }
    }

    /// LLParser::parseOptionalAttrBytes with parentheses: `(` bytes `)`.
    fn parse_attr_bytes_args(&mut self, text: &mut String) -> Result<()> {
        self.expect_attr_punct('(', "expected '('", text)?;
        let (bytes, span) = self.take_attr_u64(text)?;
        self.expect_attr_punct(')', "expected ')'", text)?;
        if bytes == 0 {
            return Err(Error::parse_at(
                "byte count specified must be non-zero",
                span,
            ));
        }
        Ok(())
    }

    /// LLParser::parseOptionalUWTableKind after `(`.
    fn parse_uwtable_args(&mut self, text: &mut String) -> Result<()> {
        self.take_attr_arg(text);
        if !self.at_attr_word(&["sync", "async"]) {
            return Err(self.error("expected unwind table kind"));
        }
        self.take_attr_arg(text);
        self.expect_attr_punct(')', "expected ')'", text)
    }

    /// LLParser::parseOptionalStackAlignment: `(` uint32 `)`.
    fn parse_stack_alignment_args(&mut self, text: &mut String) -> Result<()> {
        self.expect_attr_punct('(', "expected '('", text)?;
        let (alignment, span) = self.take_attr_u64(text)?;
        if alignment > u64::from(u32::MAX) {
            return Err(Error::parse_at("expected 32-bit integer (too large)", span));
        }
        self.expect_attr_punct(')', "expected ')'", text)?;
        if !alignment.is_power_of_two() {
            return Err(Error::parse_at(
                "stack alignment is not a power of two",
                span,
            ));
        }
        Ok(())
    }

    /// `align=N` and `alignstack=N` in an attribute group, after the keyword.
    fn parse_group_alignment(&mut self, name: &str) -> Result<Attribute> {
        if !self.at_punct('=') {
            return Err(self.error("expected '=' here"));
        }
        self.advance();
        let (value, span) = self.take_attr_u32()?;
        // C++ asserts on a number that is no alignment (divergence D-0023),
        // and adds nothing for `alignstack=0`.
        if name == "alignstack" && value == 0 {
            return Ok(Attribute(String::new()));
        }
        check_alignment(u64::from(value), span)?;
        Ok(Attribute(format!("{name}={value}")))
    }

    /// LLParser::parseOptionalAlignment with parentheses.
    fn parse_alignment_args(&mut self) -> Result<u64> {
        // AlignLoc and ParenLoc are both the `(`.
        let paren = self.peek().span;
        self.advance();
        let (alignment, _) = self.take_attr_u64(&mut String::new())?;
        if !self.at_punct(')') {
            return Err(Error::parse_at("expected ')'", paren));
        }
        self.advance();
        check_alignment(alignment, paren)
    }

    #[inline]
    fn local_lookup(&self, name: &str, numeric: bool) -> Option<LocalId> {
        if numeric {
            if let Some(index) = slot_index(name) {
                return self.slot_locals.get(index).copied().flatten();
            }
            return self.large_slot_locals.get(name).copied();
        }
        if let Some(key) = short_name_key(name) {
            let entry = self.local_cache[local_cache_index(key)];
            if entry.generation == self.local_generation && entry.key == key {
                return Some(entry.local);
            }
            return self.short_locals.get(&key).copied();
        }
        self.local_names.get(name).copied()
    }

    #[inline]
    fn local_bind(&mut self, name: Cow<'a, str>, numeric: bool, local: LocalId) -> Option<LocalId> {
        if numeric {
            if let Some(index) = slot_index(&name) {
                if self.slot_locals.len() <= index {
                    self.slot_locals.resize(index + 1, None);
                }
                return self.slot_locals[index].replace(local);
            }
            return self.large_slot_locals.insert(name, local);
        }
        if let Some(key) = short_name_key(&name) {
            self.local_cache[local_cache_index(key)] = LocalCacheEntry {
                key,
                local,
                generation: self.local_generation,
            };
            return self.short_locals.insert(key, local);
        }
        self.local_names.insert(name, local)
    }

    fn local_reference_symbol(&mut self, name: &str, numeric: bool) -> Symbol {
        if numeric && let Ok(value) = name.parse::<u32>() {
            // A reference does not define a value, so it must not consume an
            // implicit result number.
            self.slot_symbol(value)
        } else {
            self.module.intern(name)
        }
    }

    fn slot_symbol(&mut self, slot: u32) -> Symbol {
        let index = slot as usize;
        if index >= SLOT_LOCAL_LIMIT {
            return self
                .module
                .intern(&format!("{}{slot}", crate::function::LOCAL_SLOT_PREFIX));
        }
        if self.slot_symbols.len() <= index {
            self.slot_symbols.resize(index + 1, None);
        }
        if let Some(symbol) = self.slot_symbols[index] {
            return symbol;
        }
        let symbol = self
            .module
            .intern(&format!("{}{slot}", crate::function::LOCAL_SLOT_PREFIX));
        self.slot_symbols[index] = Some(symbol);
        symbol
    }

    fn local_symbol(
        &mut self,
        name: Option<(Cow<'a, str>, bool)>,
    ) -> Result<(Symbol, Cow<'a, str>, bool)> {
        match name {
            Some((name, numeric)) => {
                if name.as_bytes().contains(&0) {
                    return Err(self.error("NUL character is not allowed in names"));
                }
                if name.is_empty() {
                    let value = self.next_value;
                    self.next_value += 1;
                    let name = Cow::Owned(value.to_string());
                    let symbol = self.slot_symbol(value);
                    return Ok((symbol, name, true));
                }
                if numeric && let Ok(value) = name.parse::<u32>() {
                    self.next_value = self.next_value.max(value.saturating_add(1));
                    let symbol = self.slot_symbol(value);
                    return Ok((symbol, name, numeric));
                }
                let symbol = self.module.intern(&name);
                Ok((symbol, name, numeric))
            }
            None => {
                let value = self.next_value;
                self.next_value += 1;
                let name = Cow::Owned(value.to_string());
                let symbol = self.slot_symbol(value);
                Ok((symbol, name, true))
            }
        }
    }

    fn parse_body(&mut self, function: &mut Function) -> Result<()> {
        self.block_ids.clear();
        self.block_uses = None;
        let mut current: Option<BlockId> = None;
        let mut current_terminated = false;
        let mut pending_debug_records = Vec::new();
        // For each pending record: where LLParser reports a location that
        // is not a DILocation, and whether a `!dbg` attachment (of a legacy
        // call) gave it.
        let mut pending_record_spans: Vec<Option<(u32, bool)>> = Vec::new();
        let mut seen_uselistorder = false;
        self.resolve_forward_block_addresses(function)?;
        loop {
            let body_ends = self.at_punct('}');
            if body_ends || self.at_ident("uselistorder") {
                // Until its terminator, LLParser reads the next token as an
                // instruction of the block, which a debug record starts too.
                if current.is_some() && !current_terminated || !pending_debug_records.is_empty() {
                    return Err(self.error("expected instruction opcode"));
                }
                if current.is_none() {
                    return Err(self.error("function body requires at least one basic block"));
                }
            }
            if body_ends {
                self.advance();
                return Ok(());
            }
            if self.at_eof() {
                return Err(self.error("found end of file when expecting more instructions"));
            }
            if self.at_ident("uselistorder") {
                self.parse_uselistorder(Some(function))?;
                seen_uselistorder = true;
                continue;
            }
            if seen_uselistorder {
                return Err(self.error("expected uselistorder directive"));
            }
            if let TokenKind::DbgRecord(name) = self.peek_kind() {
                let name = name.clone();
                let record_span = self.peek().span;
                self.advance();
                pending_debug_records.push(self.parse_debug_record(
                    function,
                    &name,
                    record_span,
                )?);
                // LLParser's location is the record type, after the `#`.
                pending_record_spans.push(Some((record_span.start + 1, false)));
                continue;
            }
            if self.is_label_start() {
                let span = self.peek().span;
                let (name, is_slot) = self.parse_label_name()?;
                let block = self.define_block(function, name, span)?;
                function.blocks[block].set_name_is_slot(is_slot);
                function.mark_block_defined(block);
                current = Some(block);
                current_terminated = false;
                continue;
            }
            // LLParser's NameLoc: the instruction's first token.
            let name_loc = self.peek().span;
            let block = match current {
                Some(_block) if current_terminated => {
                    let name = self.auto_block_name();
                    let block = self.define_block(function, name, name_loc)?;
                    function.blocks[block].set_name_is_slot(true);
                    function.mark_block_defined(block);
                    current = Some(block);
                    current_terminated = false;
                    block
                }
                Some(block) => block,
                None => {
                    let name = self.auto_block_name();
                    let block = self.define_block(function, name, name_loc)?;
                    function.blocks[block].set_name_is_slot(true);
                    function.mark_block_defined(block);
                    current = Some(block);
                    current_terminated = false;
                    block
                }
            };
            let result_name = if let TokenKind::Local(name) = self.peek_kind() {
                if matches!(self.peek_kind_at(1), TokenKind::Punct('=')) {
                    let name = name.clone();
                    let numeric = self.peek().numeric;
                    self.advance();
                    self.advance();
                    Some((name, numeric))
                } else {
                    let what = if self.peek().numeric { "id" } else { "name" };
                    self.advance();
                    return Err(self.error(format!("expected '=' after instruction {what}")));
                }
            } else {
                None
            };
            // LLParser's CallLoc: the token after the instruction keyword
            // (`call`, or the `call` of `tail call`).
            let call_loc = self.tokens.get(1).span;
            let (kind, result_ty) = self.parse_instruction(function)?;
            self.resolve_own_block_addresses(function)?;
            let mut parsed = Vec::new();
            let mut debug_span = None;
            // LLParser::parseInstructionMetadata. `eat_punct` has left the
            // comma before it.
            while self.at_punct(',') {
                self.advance();
                if !matches!(self.peek_kind(), TokenKind::Meta(_)) {
                    return Err(self.error("expected metadata after comma"));
                }
                let span = self.peek().span;
                let attachment = self.parse_metadata_attachment()?;
                if attachment.kind == "dbg" {
                    debug_span = Some(span);
                }
                parsed.push(attachment);
            }
            let mut attachments = Vec::new();
            merge_metadata_attachments(&mut attachments, parsed);
            if is_debug_intrinsic(&self.module, &kind) {
                if self.saw_debug_record {
                    return Err(Error::parse_at(
                        "llvm.dbg intrinsic should not appear in a module using non-intrinsic debug info",
                        call_loc,
                    ));
                }
                self.saw_debug_intrinsic = true;
                if result_name.is_some() {
                    if result_ty.is_none() {
                        return Err(Error::parse_at(
                            "instructions returning void cannot have a name",
                            name_loc,
                        ));
                    }
                    return Err(self.error("debug intrinsic unexpectedly produced a value"));
                }
                if let Some(record) = self.upgrade_debug_intrinsic(&kind, &attachments)? {
                    pending_debug_records.push(record);
                    pending_record_spans.push(debug_span.map(|span: Span| (span.start, true)));
                }
                continue;
            }
            let terminated = kind.is_terminator();
            let inst_id = function.add_inst(block, Instruction::new(kind));
            // A new instruction has no metadata: most need no store at all.
            if !attachments.is_empty() {
                function.inst_metadata.set_metadata(inst_id, attachments);
            }
            if self.current_function.is_some() {
                for span in pending_record_spans.drain(..) {
                    let ordinal = self.record_location_spans.len() as u32;
                    match span {
                        Some((start, legacy)) => {
                            self.record_location_spans.push(start + 1);
                            if legacy {
                                self.legacy_record_ordinals.push(ordinal);
                            }
                        }
                        None => self.record_location_spans.push(0),
                    }
                }
                if let Some(span) = debug_span {
                    self.attachment_location_spans.push(span.start);
                }
            }
            pending_record_spans.clear();
            if !pending_debug_records.is_empty() {
                function
                    .inst_metadata
                    .set_debug_records(inst_id, core::mem::take(&mut pending_debug_records));
            }
            current_terminated = terminated;
            if result_name.is_some() && result_ty.is_none() {
                return Err(Error::parse_at(
                    "instructions returning void cannot have a name",
                    name_loc,
                ));
            }
            if let Some(ty) = result_ty {
                if let Some((name, true)) = &result_name
                    && let Ok(value) = name.parse::<u32>()
                {
                    self.check_value_id("instruction", "%", value, name_loc)?;
                }
                let (symbol, name, numeric) = self.local_symbol(result_name)?;
                if self.block_ids.contains(symbol) {
                    return Err(self.block_named_as_value(function, symbol, name_loc));
                }
                let local = if !self.saw_forward_local {
                    let local = function.add_local(Some(symbol), ty, inst_id);
                    if self.local_bind(name, numeric, local).is_some() {
                        return Err(Error::parse_at(
                            format!(
                                "multiple definition of local value named '{}'",
                                self.module.name(symbol)
                            ),
                            name_loc,
                        ));
                    }
                    local
                } else {
                    match self.local_lookup(&name, numeric) {
                        Some(existing)
                            if !function.local(existing).is_param()
                                && function.local(existing).def().is_none() =>
                        {
                            let previous = function.local_type(existing);
                            if previous != INVALID_TYPE && previous != ty {
                                return Err(Error::parse_at(
                                    format!(
                                        "instruction forward referenced with type '{}'",
                                        llparser_type_string(&self.module.types, previous)
                                    ),
                                    name_loc,
                                ));
                            }
                            function.define_local(existing, ty, inst_id);
                            existing
                        }
                        Some(_) => {
                            return Err(Error::parse_at(
                                format!(
                                    "multiple definition of local value named '{}'",
                                    self.module.name(symbol)
                                ),
                                name_loc,
                            ));
                        }
                        None => {
                            let local = function.add_local(Some(symbol), ty, inst_id);
                            self.local_bind(name, numeric, local);
                            local
                        }
                    }
                };
                if numeric {
                    function.set_local_name_is_slot(local, true);
                }
                function.set_inst_result(inst_id, Some(local));
            }
        }
    }

    fn parse_label_name(&mut self) -> Result<(Symbol, bool)> {
        let token = self.take();
        let quoted = token.quoted || matches!(token.kind, TokenKind::Str(_));
        let name = match token.kind {
            TokenKind::Ident(name) | TokenKind::Local(name) => name,
            TokenKind::Comdat(name) => Cow::Owned(format!("${name}")),
            TokenKind::Int(value) => Cow::Owned(if value > i128::MAX as u128 {
                (value as i128).to_string()
            } else {
                value.to_string()
            }),
            TokenKind::Str(bytes) => Cow::Owned(
                String::from_utf8(bytes.into_owned())
                    .map_err(|_| Error::parse_at("label is not valid UTF-8", token.span))?,
            ),
            _ => return Err(Error::parse_at("expected a basic block label", token.span)),
        };
        self.expect_punct(':')?;
        if name.as_bytes().contains(&0) {
            return Err(Error::parse_at(
                "NUL character is not allowed in names",
                token.span,
            ));
        }
        if name.is_empty() {
            let value = self.next_value;
            self.next_value += 1;
            let symbol = self.block_symbol(&value.to_string(), true);
            return Ok((symbol, true));
        }
        let is_slot = !quoted && name.bytes().all(|byte| byte.is_ascii_digit());
        if is_slot && let Ok(value) = name.parse::<u32>() {
            self.check_value_id("label", "", value, token.span)?;
            self.next_value = self.next_value.max(value.saturating_add(1));
        }
        let symbol = self.block_symbol(&name, is_slot);
        Ok((symbol, is_slot))
    }

    /// LLParser::checkValueID against the function's next number: values
    /// and blocks share one numbering, which only goes up.
    fn check_value_id(&self, kind: &str, prefix: &str, id: u32, loc: Span) -> Result<()> {
        if id < self.next_value {
            return Err(Error::parse_at(
                format!(
                    "{kind} expected to be numbered '{prefix}{}' or greater",
                    self.next_value
                ),
                loc,
            ));
        }
        Ok(())
    }

    fn auto_block_name(&mut self) -> Symbol {
        let value = self.next_value;
        self.next_value += 1;
        self.block_symbol(&value.to_string(), true)
    }

    /// PerFunctionState::defineBB.
    fn define_block(
        &mut self,
        function: &mut Function,
        symbol: Symbol,
        span: Span,
    ) -> Result<BlockId> {
        if let Some(block) = self.block_ids.get(symbol) {
            return Ok(block);
        }
        let name = self.module.name(symbol);
        let slot = name.strip_prefix(crate::function::LOCAL_SLOT_PREFIX);
        if self
            .local_lookup(slot.unwrap_or(name), slot.is_some())
            .is_some()
        {
            return Err(Error::parse_at(
                match slot {
                    Some(slot) => format!("unable to create block numbered '{slot}'"),
                    None => format!("unable to create block named '{name}'"),
                },
                span,
            ));
        }
        let block = function.add_block_placeholder(symbol);
        self.block_ids.insert(symbol, block);
        Ok(block)
    }

    /// The error of PerFunctionState::setInstName for the name of a block.
    #[cold]
    fn block_named_as_value(&self, function: &Function, symbol: Symbol, span: Span) -> Error {
        let defined = self
            .block_ids
            .get(symbol)
            .is_some_and(|block| function.blocks[block].is_defined());
        if defined {
            let name = self.module.name(symbol);
            return Error::parse_at(
                format!("multiple definition of local value named '{name}'"),
                span,
            );
        }
        Error::parse_at("instruction forward referenced with type 'label'", span)
    }

    fn block_symbol(&mut self, name: &str, slot: bool) -> Symbol {
        if slot {
            self.module.intern(&format!("\u{1}{name}"))
        } else {
            self.module.intern(name)
        }
    }

    /// A `LabelStr` or `LabelID` token: a name with a colon right after it.
    fn is_label_start(&self) -> bool {
        match self.peek_kind() {
            TokenKind::Ident(_) | TokenKind::Int(_) | TokenKind::Str(_) | TokenKind::Comdat(_) => {
                matches!(self.peek_kind_at(1), TokenKind::Punct(':'))
                    && self.tokens.get(1).span.start == self.peek().span.end
            }
            _ => false,
        }
    }

    /// Reads `("name"` and the parameters of a target type.
    fn parse_target_type(&mut self, open: &mut OpenTypes) -> Result<Option<TypeId>> {
        self.expect_punct('(')?;
        let name = self.expect_string()?;
        self.parse_target_params(name, Vec::new(), open)
    }

    /// Reads a target type from its next `,` or `)`, or leaves it in `open`
    /// when a type parameter comes next.
    fn parse_target_params(
        &mut self,
        name: String,
        types: Vec<TypeId>,
        open: &mut OpenTypes,
    ) -> Result<Option<TypeId>> {
        let mut ints = Vec::new();
        while self.eat_punct(',') {
            if apsint(self.peek()).is_some() {
                ints.push(self.expect_uint32()?);
            } else if !ints.is_empty() {
                return Err(self.error("expected uint32 param"));
            } else {
                open.push(OpenType::Target { name, types });
                return Ok(None);
            }
        }
        self.expect_token(')', "expected ')' in target extension type")?;
        let error = match name.as_str() {
            "aarch64.svcount" if !types.is_empty() || !ints.is_empty() => {
                Some("target extension type aarch64.svcount should have no parameters")
            }
            "riscv.vector.tuple" if types.len() != 1 || ints.len() != 1 => Some(
                "target extension type riscv.vector.tuple should have one type parameter and one integer parameter",
            ),
            "amdgcn.named.barrier" if !types.is_empty() || ints.len() != 1 => Some(
                "target extension type amdgcn.named.barrier should have no type parameters and one integer parameter",
            ),
            "amdgpu.stridemark" if !types.is_empty() || ints.len() > 1 => Some(
                "target extension type amdgpu.stridemark should have no type parameters and at most one integer parameter",
            ),
            _ => None,
        };
        if let Some(message) = error {
            return Err(self.error(message));
        }
        Ok(Some(self.module.types.intern(Type::Target {
            name: Arc::from(name.as_str()),
            types,
            ints,
        })))
    }

    /// `LLParser::parseType`.
    fn parse_type(&mut self) -> Result<TypeId> {
        // No other type starts with it, and none but it is void.
        if self.at_ident("void") {
            return self.parse_type_from_void();
        }
        self.parse_type_with_void()
    }

    #[cold]
    fn parse_type_from_void(&mut self) -> Result<TypeId> {
        let span = self.peek().span;
        let ty = self.parse_type_with_void()?;
        self.reject_void(ty, span)?;
        Ok(ty)
    }

    /// `LLParser::parseType` with `AllowVoid`: what a function returns.
    fn parse_type_or_void(&mut self) -> Result<TypeId> {
        self.parse_type_with_void()
    }

    #[inline(always)]
    fn parse_type_with_void(&mut self) -> Result<TypeId> {
        // Nearly every type is one token.
        match self.parse_type_start()? {
            TypeStart::Type(ty) if !self.at_type_suffix() => Ok(ty),
            start => self.parse_compound_type(start, true),
        }
    }

    /// Whether `*`, `addrspace(n)*` or a parameter list follows a type.
    #[inline(always)]
    fn at_type_suffix(&self) -> bool {
        match self.peek_kind() {
            TokenKind::Punct(punct) => matches!(punct, '*' | '('),
            TokenKind::Ident(text) => &**text == "addrspace",
            _ => false,
        }
    }

    /// Reads the rest of a type. The types around the one being read are kept
    /// in a list, so the nesting depth of the input does not use the thread's
    /// stack. Without `suffixes` the type ends with its last bracket, whatever
    /// follows it.
    #[inline(never)]
    fn parse_compound_type(&mut self, mut start: TypeStart, suffixes: bool) -> Result<TypeId> {
        let mut open = OpenTypes::default();
        loop {
            let mut head = match start {
                TypeStart::Type(ty) => Some(ty),
                TypeStart::Open(token) => self.parse_type_open(token, &mut open)?,
            };
            while let Some(base) = head {
                if !suffixes && open.innermost.is_none() {
                    return Ok(base);
                }
                let Some(ty) = self.parse_type_suffixes(base, &mut open)? else {
                    break;
                };
                let Some(outer) = open.pop() else {
                    return Ok(ty);
                };
                head = self.parse_type_tail(outer, ty, &mut open)?;
            }
            start = self.parse_type_start()?;
        }
    }

    /// Reads a type of one token, or the token that opens a compound type.
    #[inline(always)]
    fn parse_type_start(&mut self) -> Result<TypeStart> {
        let token = self.take();
        let span = token.span;
        let base = match token.kind {
            TokenKind::Ident(text) => match &*text {
                "void" => self.module.types.void(),
                "label" => self.module.types.intern(Type::Label),
                "token" => self.module.types.intern(Type::Token),
                "x86_mmx" => self.module.types.x86_mmx(),
                "target" => return Ok(TypeStart::Open('t')),
                "metadata" => self.module.types.intern(Type::Metadata),
                "ptr" => {
                    let addrspace = if self.eat_ident("addrspace") {
                        self.parse_addrspace()?
                    } else {
                        0
                    };
                    self.module.types.pointer_in(addrspace)
                }
                "half" => self.module.types.float(FloatKind::Half),
                "bfloat" => self.module.types.float(FloatKind::BFloat),
                "float" => self.module.types.float(FloatKind::Float),
                "double" => self.module.types.float(FloatKind::Double),
                "fp128" => self.module.types.float(FloatKind::Fp128),
                "x86_fp80" => self.module.types.float(FloatKind::X86Fp80),
                "ppc_fp128" => self.module.types.float(FloatKind::PpcFp128),
                "i1" => self.module.types.int(1),
                "i8" => self.module.types.int(8),
                "i16" => self.module.types.int(16),
                "i32" => self.module.types.int(32),
                "i64" => self.module.types.int(64),
                "i128" => self.module.types.int(128),
                other => {
                    let digits = other.strip_prefix(['i', 'b']).unwrap_or_default();
                    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                        return Err(Error::parse_at("expected type", span));
                    }
                    match digits.parse::<u32>() {
                        Ok(bits) if valid_bit_width(bits) && other.starts_with('i') => {
                            self.module.types.int(bits)
                        }
                        Ok(bits) if valid_bit_width(bits) => self.module.types.byte(bits),
                        _ => {
                            return Err(Error::parse_at(
                                "bitwidth for integer or byte type out of range",
                                span,
                            ));
                        }
                    }
                }
            },
            TokenKind::Local(name) => {
                let name = struct_token_key(name, token.numeric);
                let symbol = self.module.intern(&name);
                match self.module.type_alias(symbol) {
                    Some(ty) => ty,
                    None => self.struct_reference(&name, span),
                }
            }
            TokenKind::Punct(open @ ('[' | '<' | '{')) => return Ok(TypeStart::Open(open)),
            _ => {
                return Err(Error::parse_at("expected type", span));
            }
        };
        Ok(TypeStart::Type(base))
    }

    /// Reads a compound type after its first token up to its first nested
    /// type, and leaves it in `open`; or all of it when it has none.
    fn parse_type_open(&mut self, token: char, open: &mut OpenTypes) -> Result<Option<TypeId>> {
        match token {
            '[' => {
                let len = self.parse_element_count()?;
                let element_span = self.peek().span;
                open.push(OpenType::Array { len, element_span });
                Ok(None)
            }
            '{' => self.parse_struct_head(false, open),
            '<' if self.eat_punct('{') => self.parse_struct_head(true, open),
            '<' => {
                let scalable = self.eat_ident("vscale");
                if scalable && !self.eat_ident("x") {
                    return Err(self.error("expected 'x' after vscale"));
                }
                let size_span = self.peek().span;
                let size = self.parse_element_count()?;
                open.push(OpenType::Vector {
                    size,
                    size_span,
                    scalable,
                    element_span: self.peek().span,
                });
                Ok(None)
            }
            _ => self.parse_target_type(open),
        }
    }

    /// The number of elements of an array or a vector, up to its `x`.
    #[inline(always)]
    fn parse_element_count(&mut self) -> Result<u64> {
        let token = self.peek();
        let count = match token.kind {
            TokenKind::Int(count) if !token.negative && count <= u128::from(u64::MAX) => count,
            _ => match apsint(token) {
                Some((count, false, ..=64)) => count,
                _ => return Err(self.error("expected number in address space")),
            },
        };
        self.advance();
        if !self.eat_ident("x") {
            return Err(self.error("expected 'x' after element count"));
        }
        Ok(count as u64)
    }

    /// Reads the fields of a struct after its `{` up to the first one.
    fn parse_struct_head(&mut self, packed: bool, open: &mut OpenTypes) -> Result<Option<TypeId>> {
        if self.eat_punct('}') {
            return self.finish_struct(Vec::new(), packed).map(Some);
        }
        open.push(OpenType::Struct {
            fields: Vec::new(),
            packed,
            field_span: self.peek().span,
        });
        Ok(None)
    }

    /// Builds a struct after its `}`.
    fn finish_struct(&mut self, fields: Vec<TypeId>, packed: bool) -> Result<TypeId> {
        if packed {
            self.expect_token('>', "expected '>' at end of packed struct")?;
        }
        Ok(self.module.types.intern(Type::Struct {
            fields,
            packed,
            name: None,
        }))
    }

    /// Reads what follows `ty` in the type around it. That type is finished,
    /// or goes back to `open` when another nested type follows.
    fn parse_type_tail(
        &mut self,
        outer: OpenType,
        ty: TypeId,
        open: &mut OpenTypes,
    ) -> Result<Option<TypeId>> {
        let finished = match outer {
            OpenType::Array { len, element_span } => {
                let is_element = self.module.types.is_aggregate_element(ty);
                if !is_element {
                    self.reject_void(ty, element_span)?;
                }
                self.expect_token(']', "expected end of sequential type")?;
                if !is_element {
                    return Err(Error::parse_at("invalid array element type", element_span));
                }
                self.module.types.array(ty, len)
            }
            OpenType::Vector {
                size,
                size_span,
                scalable,
                element_span,
            } => {
                let is_element = self.module.types.is_vector_element(ty);
                if !is_element {
                    self.reject_void(ty, element_span)?;
                }
                self.expect_token('>', "expected end of sequential type")?;
                // LLParser::parseArrayVectorType checks these after `>`.
                if size == 0 {
                    return Err(Error::parse_at("zero element vector is illegal", size_span));
                }
                let Ok(len) = u32::try_from(size) else {
                    return Err(Error::parse_at("size too large for vector", size_span));
                };
                if !is_element {
                    return Err(Error::parse_at("invalid vector element type", element_span));
                }
                self.module.types.vector(ty, len, scalable)
            }
            OpenType::Struct {
                mut fields,
                packed,
                field_span,
            } => {
                if !self.module.types.is_aggregate_element(ty) {
                    self.reject_void(ty, field_span)?;
                    return Err(Error::parse_at(
                        "invalid element type for struct",
                        field_span,
                    ));
                }
                fields.push(ty);
                if self.eat_punct(',') {
                    let field_span = self.peek().span;
                    open.push(OpenType::Struct {
                        fields,
                        packed,
                        field_span,
                    });
                    return Ok(None);
                }
                self.expect_token('}', "expected '}' at end of struct")?;
                self.finish_struct(fields, packed)?
            }
            OpenType::Function {
                return_type,
                mut params,
                param_span,
            } => {
                self.check_argument_type(ty, param_span)?;
                params.push(ty);
                let mut varargs = false;
                if self.eat_punct(',') {
                    varargs = self.eat_ellipsis();
                    if !varargs {
                        let param_span = self.peek().span;
                        open.push(OpenType::Function {
                            return_type,
                            params,
                            param_span,
                        });
                        return Ok(None);
                    }
                }
                self.expect_punct(')')?;
                self.module.types.function(return_type, params, varargs)
            }
            OpenType::Target { name, mut types } => {
                types.push(ty);
                return self.parse_target_params(name, types, open);
            }
        };
        Ok(Some(finished))
    }

    /// Reads the `*`, `addrspace(n)*` and parameter lists after a type, or
    /// leaves a function type in `open` when its first parameter follows.
    fn parse_type_suffixes(
        &mut self,
        mut base: TypeId,
        open: &mut OpenTypes,
    ) -> Result<Option<TypeId>> {
        // Opaque pointers make repeated typed-pointer stars collapse to one
        // `ptr`, while a literal `ptr` must not be followed by `*`.
        let mut typed_pointer = false;
        loop {
            if matches!(self.peek_kind(), TokenKind::Punct('*')) {
                if !typed_pointer && matches!(self.module.types.get(base), Type::Pointer(_)) {
                    return Err(self.error("ptr* is invalid - use ptr instead"));
                }
                self.check_pointee(base, "pointers to void are invalid - use i8* instead")?;
                self.advance();
                base = self.module.types.pointer();
                typed_pointer = true;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(text) if &**text == "addrspace") {
                if !typed_pointer && matches!(self.module.types.get(base), Type::Pointer(_)) {
                    return Err(self.error("ptr* is invalid - use ptr instead"));
                }
                self.check_pointee(base, "pointers to void are invalid; use i8* instead")?;
                self.advance();
                let addrspace = self.parse_addrspace()?;
                self.expect_token('*', "expected '*' in address space")?;
                base = self.module.types.pointer_in(addrspace);
                typed_pointer = true;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Punct('(')) {
                if !self.module.types.is_return_type(base) {
                    return Err(self.error("invalid function return type"));
                }
                self.advance();
                let varargs = self.eat_ellipsis();
                if !varargs && !self.at_punct(')') {
                    let param_span = self.peek().span;
                    open.push(OpenType::Function {
                        return_type: base,
                        params: Vec::new(),
                        param_span,
                    });
                    return Ok(None);
                }
                self.expect_punct(')')?;
                base = self.module.types.function(base, Vec::new(), varargs);
                continue;
            }
            break;
        }
        Ok(Some(base))
    }

    /// `PointerType::isValidElementType`, at the token that makes a pointer.
    fn check_pointee(&self, ty: TypeId, void_message: &str) -> Result<()> {
        let message = match self.module.types.get(ty) {
            Type::Label => "basic block pointers are invalid",
            Type::Void => void_message,
            Type::Metadata | Type::Token => "pointer to this type is invalid",
            _ => return Ok(()),
        };
        Err(self.error(message))
    }

    /// LLParser::parseType without AllowVoid, for a type parsed at `span`.
    fn reject_void(&self, ty: TypeId, span: Span) -> Result<()> {
        if self.module.types.get(ty).is_void() {
            return Err(Error::parse_at(
                "void type only allowed for function results",
                span,
            ));
        }
        Ok(())
    }

    /// `FunctionType::isValidArgumentType`, for the type at `span`. A named
    /// type without a body yet is opaque to LLParser.
    fn check_argument_type(&self, ty: TypeId, span: Span) -> Result<()> {
        self.reject_void(ty, span)?;
        let types = &self.module.types;
        let valid = match types.get(ty) {
            Type::Function { .. } | Type::Label | Type::Opaque => false,
            Type::Struct { name: Some(_), .. } => types.is_defined(ty) && !types.is_opaque(ty),
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(Error::parse_at("invalid type for function argument", span))
        }
    }

    fn parse_constant(&mut self, ty: TypeId) -> Result<ConstId> {
        let id = self.parse_constant_inner(ty)?;
        self.record_constant_use(id);
        Ok(id)
    }

    fn record_aggregate_uses(&mut self, id: ConstId) {
        let len = match &self.module.constant(id).kind {
            ConstKind::Aggregate(elements) => elements.len(),
            _ => return,
        };
        for index in 0..len {
            let element = match &self.module.constant(id).kind {
                ConstKind::Aggregate(elements) => elements[index],
                _ => unreachable!(),
            };
            self.record_constant_use(element);
        }
    }

    fn record_use(&mut self, key: UseKey) {
        if !self.record_uses {
            return;
        }
        let key = self.defined_use_key(key);
        if let Some(frame) = self.use_frames.last_mut() {
            frame.push(key);
            return;
        }
        self.use_orders.entry(key).or_default().record(None);
    }

    /// The key of a global or function by its name: before the definition, a
    /// placeholder of either kind can stand for it.
    fn defined_use_key(&self, key: UseKey) -> UseKey {
        let name = match key {
            UseKey::Function(id) => self.module.functions[id].name,
            UseKey::Global(id) => self.module.globals[id].name,
            UseKey::Forward(name) => name,
            UseKey::Local { .. } | UseKey::Const(_) => return key,
        };
        self.defined_uses
            .get(&name)
            .copied()
            .unwrap_or(UseKey::Forward(name))
    }

    /// LLParser gives the uses of a forward reference to the global or
    /// function that is defined with the name.
    fn define_uses(&mut self, name: Symbol, key: UseKey) {
        self.defined_uses.insert(name, key);
        if let Some(mut order) = self.use_orders.remove(&UseKey::Forward(name)) {
            order.replace_value();
            self.use_orders.insert(key, order);
        }
    }

    /// Parses a constant, reusing an identical constant expression.
    ///
    /// LLParser builds each expression through `ConstantExpr::get`, which
    /// returns the existing expression or a folded value. Only a constant
    /// that is built uses its operands, and it makes those uses after the
    /// constants nested in it.
    fn parse_constant_inner(&mut self, ty: TypeId) -> Result<ConstId> {
        let uses = self.open_uses();
        let outer = self.open_constants.len();
        if let Some(id) = self.start_constant(ty)? {
            return Ok(self.close_uses(uses, id));
        }
        self.open_constants[outer].uses = uses;
        self.parse_open_constants(outer)
    }

    /// Reads the constants in `open_constants` from `outer` on, and returns
    /// the first of them.
    #[inline(never)]
    fn parse_open_constants(&mut self, outer: usize) -> Result<ConstId> {
        loop {
            let mut id = match self.parse_open_operand_type()? {
                Some(ty) => {
                    // An aggregate right inside another one makes its uses
                    // with it.
                    let nested = matches!(
                        self.open_constants.last(),
                        Some(OpenConstant {
                            kind: OpenConstantKind::Aggregate(_),
                            ..
                        })
                    ) && matches!(self.peek_kind(), TokenKind::Punct('[' | '<' | '{'));
                    let uses = if nested { None } else { self.open_uses() };
                    let depth = self.open_constants.len();
                    let Some(id) = self.start_constant(ty)? else {
                        self.open_constants[depth].uses = uses;
                        continue;
                    };
                    self.close_uses(uses, id)
                }
                None => self.finish_open_constant()?,
            };
            loop {
                if self.open_constants.len() == outer {
                    return Ok(id);
                }
                if self.add_open_operand(id)? {
                    break;
                }
                id = self.finish_open_constant()?;
            }
        }
    }

    /// Leaves a constant in `open_constants` for its operands to be read.
    fn open_constant(&mut self, kind: OpenConstantKind, ty: TypeId, span: Span) {
        self.open_constants.push(OpenConstant {
            kind,
            ty,
            span,
            operands: self.open_operands.len(),
            operand_ty: INVALID_TYPE,
            uses: None,
        });
    }

    /// Reads the type before the next operand of the innermost open constant,
    /// or the end of an aggregate without elements.
    fn parse_open_operand_type(&mut self) -> Result<Option<TypeId>> {
        let top = self.open_constants.len() - 1;
        let open = &self.open_constants[top];
        let ty = match &open.kind {
            OpenConstantKind::Aggregate(frame) => {
                if frame.values.is_empty() && self.eat_punct(frame.close()) {
                    let OpenConstantKind::Aggregate(frame) = &self.open_constants[top].kind else {
                        unreachable!("the innermost constant is an aggregate");
                    };
                    if matches!(frame.opener, AggregateOpener::PackedStruct) {
                        self.expect_punct('>')?;
                    }
                    return Ok(None);
                }
                let ty = self.parse_type()?;
                if let OpenConstantKind::Aggregate(frame) = &mut self.open_constants[top].kind {
                    frame.note_element_type(ty, &self.module.types);
                }
                return Ok(Some(ty));
            }
            OpenConstantKind::NoCfi | OpenConstantKind::DsoLocalEquivalent => open.ty,
            // LLParser::parseGlobalValueVector.
            OpenConstantKind::Gep { .. }
            | OpenConstantKind::ExtractElement
            | OpenConstantKind::InsertElement
            | OpenConstantKind::ShuffleVector
                if self.at_ident("inrange")
                    || self.open_operands.len() == open.operands
                        && [')', ']', '}', '>']
                            .iter()
                            .any(|&close| self.at_punct(close)) =>
            {
                return Ok(None);
            }
            _ => self.parse_type()?,
        };
        self.open_constants[top].operand_ty = ty;
        Ok(Some(ty))
    }

    /// Gives the innermost open constant its next operand, and reads the comma
    /// after it. Returns whether another operand follows.
    fn add_open_operand(&mut self, id: ConstId) -> Result<bool> {
        let open = self
            .open_constants
            .last_mut()
            .expect("a constant is being read");
        // How many operands there have to be at least and can be at most.
        let (least, most, message) = match &mut open.kind {
            OpenConstantKind::Aggregate(frame) => {
                frame.values.push(id);
                return Ok(self.eat_punct(','));
            }
            OpenConstantKind::Gep { .. }
            | OpenConstantKind::ExtractElement
            | OpenConstantKind::InsertElement
            | OpenConstantKind::ShuffleVector => (0, usize::MAX, ""),
            OpenConstantKind::Ptrauth => (2, 5, "expected comma in constant ptrauth expression"),
            OpenConstantKind::Binary { .. } => (2, 2, "expected comma in binary constantexpr"),
            OpenConstantKind::Splat
            | OpenConstantKind::NoCfi
            | OpenConstantKind::DsoLocalEquivalent
            | OpenConstantKind::Cast(_) => (1, 1, ""),
        };
        let operand = Operand::constant(open.operand_ty, id);
        let first = open.operands;
        self.open_operands.push(operand);
        self.record_constant_use(id);
        let count = self.open_operands.len() - first;
        if count < least {
            self.expect_token(',', message)?;
            return Ok(true);
        }
        Ok(count < most && self.eat_punct(','))
    }

    /// Reads the end of the innermost open constant and builds it.
    fn finish_open_constant(&mut self) -> Result<ConstId> {
        let OpenConstant {
            kind,
            ty,
            span,
            operands,
            uses,
            ..
        } = self.open_constants.pop().expect("a constant is being read");
        let id = match kind {
            OpenConstantKind::Aggregate(frame) => self.finish_aggregate_constant(frame)?,
            OpenConstantKind::Gep {
                flags,
                inrange,
                source_ty,
            } => self.finish_const_gep(ty, flags, inrange, source_ty, span, operands)?,
            OpenConstantKind::ExtractElement => {
                self.finish_const_extractelement(ty, span, operands)?
            }
            OpenConstantKind::InsertElement => {
                self.finish_const_insertelement(ty, span, operands)?
            }
            OpenConstantKind::ShuffleVector => {
                self.finish_const_shufflevector(ty, span, operands)?
            }
            OpenConstantKind::Splat => self.finish_const_splat(ty, span, operands)?,
            OpenConstantKind::Ptrauth => self.finish_const_ptrauth(ty, span, operands)?,
            OpenConstantKind::NoCfi | OpenConstantKind::DsoLocalEquivalent => {
                let no_cfi = matches!(kind, OpenConstantKind::NoCfi);
                self.finish_const_global_marker(ty, no_cfi, operands)
            }
            OpenConstantKind::Cast(op) => self.finish_const_cast(ty, op, span, operands)?,
            OpenConstantKind::Binary { op, flags } => {
                self.finish_const_binary(ty, op, flags, span, operands)?
            }
        };
        Ok(self.close_uses(uses, id))
    }

    /// Takes the operands from `first` on of the constant just closed: their
    /// written types and values.
    fn take_open_operands<const N: usize>(&mut self, first: usize) -> [(TypeId, ConstId); N] {
        let operands = &self.open_operands[first..];
        let taken = std::array::from_fn(|index| {
            let operand = operands[index];
            let id = operand_const_id(operand).expect("a constant's operands are constants");
            (operand.ty, id)
        });
        self.open_operands.truncate(first);
        taken
    }

    /// Starts the uses of a constant, when they are counted per constant.
    #[inline(always)]
    fn open_uses(&mut self) -> Option<UseScope> {
        if !self.intern_exprs {
            return None;
        }
        self.use_frames.push(Vec::new());
        Some(UseScope {
            constants: self.module.constants.len(),
            results: self.frame_results.len(),
        })
    }

    #[inline(always)]
    fn close_uses(&mut self, uses: Option<UseScope>, id: ConstId) -> ConstId {
        match uses {
            Some(uses) => self.close_use_scope(uses, id),
            None => id,
        }
    }

    /// Counts the uses `id` makes of its operands if it is new, and returns
    /// the equal expression built before it if there is one.
    fn close_use_scope(&mut self, uses: UseScope, mut id: ConstId) -> ConstId {
        let frame = self.use_frames.pop().expect("use frame");
        // A fold can return one of the constants just parsed inside this one.
        let mut built =
            id.index() >= uses.constants && !self.frame_results[uses.results..].contains(&id);
        self.frame_results.truncate(uses.results);
        if built {
            match &self.module.constant(id).kind {
                ConstKind::Expr(expr) => {
                    let key = (self.module.constant(id).ty, expr.clone());
                    match self.const_exprs.entry(key) {
                        std::collections::hash_map::Entry::Occupied(entry) => {
                            if *entry.get() != id && id.index() + 1 == self.module.constants.len() {
                                self.module.constants.pop();
                            }
                            id = *entry.get();
                            built = false;
                        }
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(id);
                        }
                    }
                }
                ConstKind::Aggregate(_) => {}
                // A scalar folded from an expression uses nothing.
                _ => built = false,
            }
        }
        if built {
            self.pending_uses
                .extend(frame.into_iter().map(|key| (key, id)));
        }
        if self.use_frames.is_empty() {
            self.frame_results.clear();
            for (key, user) in std::mem::take(&mut self.pending_uses) {
                self.use_orders.entry(key).or_default().record(Some(user));
            }
        } else {
            self.frame_results.push(id);
        }
        id
    }

    fn constant_use_key(&self, id: ConstId) -> Option<UseKey> {
        Some(match self.module.constant(id).kind {
            ConstKind::Global(global) => UseKey::Global(global),
            ConstKind::Function(function) => UseKey::Function(function),
            ConstKind::Int(_)
            | ConstKind::Float(_)
            | ConstKind::Float128(_)
            | ConstKind::Null
            | ConstKind::Undef
            | ConstKind::Poison
            | ConstKind::ZeroInitializer
            | ConstKind::Aggregate(_) => UseKey::Const(id),
            // Without interning, a repeated expression is a second constant
            // and its uses cannot be counted as LLParser counts them.
            ConstKind::Expr(_) if self.intern_exprs => UseKey::Const(id),
            ConstKind::String(_)
            | ConstKind::Expr(_)
            | ConstKind::BlockAddress { .. }
            | ConstKind::InlineAsm(_) => return None,
        })
    }

    fn record_constant_use(&mut self, id: ConstId) {
        if let Some(key) = self.constant_use_key(id) {
            self.record_use(key);
        }
    }

    fn record_function_header_uses(&mut self, function: &Function) -> Result<()> {
        // LLParser installs header operands in this order after parsing them,
        // independent of their textual order.
        for operand in [
            function.personality(),
            function.prefix(),
            function.prologue(),
        ]
        .into_iter()
        .flatten()
        {
            self.record_operand_use(operand)?;
        }
        Ok(())
    }

    fn record_operand_use(&mut self, operand: Operand) -> Result<()> {
        let key = match operand.kind() {
            OperandKind::Local(id) => {
                let Some(function) = self.current_function else {
                    return Err(self.error("invalid use of function-local name"));
                };
                UseKey::Local {
                    function,
                    local: id,
                }
            }
            OperandKind::Const(_) => return Ok(()),
            OperandKind::Global(id) => UseKey::Global(id),
            OperandKind::Function(id) => UseKey::Function(id),
            OperandKind::Metadata(_) => return Ok(()),
        };
        self.record_use(key);
        Ok(())
    }

    /// Reads a constant without operands, or leaves one with operands in
    /// `open_constants` at the first of them and returns `None`.
    fn start_constant(&mut self, ty: TypeId) -> Result<Option<ConstId>> {
        let token = self.take();
        let span = token.span;
        let quoted = token.quoted;
        // A label, whatever its name. A bracket or a sigil starts none.
        let may_be_label = !matches!(
            token.kind,
            TokenKind::Punct(_) | TokenKind::Global(_) | TokenKind::Local(_)
        );
        if may_be_label && self.at_punct(':') && self.peek().span.start == span.end {
            // C++ reads the `c` before a string apart.
            let (message, start) = match token.kind {
                TokenKind::CStr(_) => ("expected string", token.span.start + 1),
                _ => ("expected value token", token.span.start),
            };
            let span = Span::new(start as usize, token.span.end as usize);
            return Err(Error::parse_at(message, span));
        }
        Ok(Some(match token.kind {
            TokenKind::Int(_) | TokenKind::WideInt(_) => {
                let Some(bits) = self.module.types.get(ty).int_bits() else {
                    let message = "integer/byte constant must have integer/byte type";
                    return Err(self.value_type_error(ty, message, span));
                };
                let (value, high_bits) = match token.kind {
                    TokenKind::Int(value) => (value, false),
                    TokenKind::WideInt(text) => {
                        let ([low, high, top], fits) = wide_int(text);
                        let value = u128::from(low) | u128::from(high) << 64;
                        (value, top != 0 || !fits)
                    }
                    _ => unreachable!("matched an integer"),
                };
                if bits > 128 && (value != 0 || high_bits) {
                    return Err(self.error(format!(
                        "integer constants wider than 128 bits are not supported (found i{bits})"
                    )));
                }
                let value = mask_int(value, bits);
                self.module.const_int(ty, value)
            }
            TokenKind::Float(text) => {
                let Type::Float(kind) = *self.module.types.get(ty) else {
                    let message = if is_double_bits(&text) {
                        "floating point constant invalid for type"
                    } else {
                        "floating-point constant invalid for type"
                    };
                    return Err(Error::parse_at(message, span));
                };
                let bits = parse_float_literal(&text, kind)
                    .map_err(|message| Error::parse_at(message, span))?;
                match kind {
                    FloatKind::Fp128 | FloatKind::PpcFp128 | FloatKind::X86Fp80 => {
                        self.module.const_float128(ty, bits)
                    }
                    _ => self.module.const_float_bits(ty, bits as u64),
                }
            }
            TokenKind::CStr(bytes) => self.string_constant(ty, bytes, span)?,
            TokenKind::Global(name) => {
                let symbol = self.reference_symbol(&name, quoted, span)?;
                if let Some(open) = self.open_constants.last()
                    && matches!(open.kind, OpenConstantKind::DsoLocalEquivalent)
                {
                    self.check_dso_local_equivalent(symbol, ty, open.span, span)?;
                } else if self.module.types.is_valid(ty) {
                    self.check_global_reference(symbol, ty, span)?;
                }
                if self.module.global_named(symbol).is_none()
                    && self.module.name(symbol).starts_with("llvm.")
                    && self
                        .module
                        .function_named(symbol)
                        .is_none_or(|id| self.module.functions[id].is_placeholder)
                {
                    self.intrinsic_non_callee.entry(symbol).or_insert(span);
                }
                let kind = if let Some(id) = self.module.function_named(symbol) {
                    ConstKind::Function(id)
                } else if let Some(id) = self.module.global_named(symbol) {
                    ConstKind::Global(id)
                } else {
                    ConstKind::Function(self.module.function_or_insert(symbol))
                };
                self.module.add_constant(Constant::new(ty, kind))
            }
            TokenKind::Ident(text) => {
                let open = match &*text {
                    "getelementptr" => Some(self.open_const_gep()?),
                    // C++ reads `c` apart from its string: `c "a"` is one, too.
                    "c" => {
                        // `"a":` is a label.
                        if !matches!(self.peek_kind(), TokenKind::Str(_)) || self.is_label_start() {
                            return Err(self.error("expected string"));
                        }
                        let TokenKind::Str(bytes) = self.take().kind else {
                            unreachable!("a string was just seen");
                        };
                        return Ok(Some(self.string_constant(ty, bytes, span)?));
                    }
                    "extractelement" => Some(OpenConstantKind::ExtractElement),
                    "insertelement" => Some(OpenConstantKind::InsertElement),
                    "shufflevector" => Some(OpenConstantKind::ShuffleVector),
                    "blockaddress" => {
                        return self.parse_const_blockaddress(ty, span).map(Some);
                    }
                    // Only a callee has the type that this needs.
                    "asm" => {
                        self.parse_inline_asm_strings(INVALID_TYPE)?;
                        let message = "invalid type for inline asm constraint string";
                        return Err(self.value_type_error(ty, message, span));
                    }
                    "splat" => Some(OpenConstantKind::Splat),
                    "ptrauth" => Some(OpenConstantKind::Ptrauth),
                    "no_cfi" => {
                        self.require_global_name("expected global value name in no_cfi")?;
                        Some(OpenConstantKind::NoCfi)
                    }
                    "dso_local_equivalent" => {
                        let message = "expected global value name in dso_local_equivalent";
                        self.require_global_name(message)?;
                        Some(OpenConstantKind::DsoLocalEquivalent)
                    }
                    _ => match CastOp::parse(&text) {
                        Some(_) if is_removed_constexpr(&text) => None,
                        Some(op) => Some(OpenConstantKind::Cast(op)),
                        None => BinOp::parse(&text)
                            .filter(|_| !is_removed_constexpr(&text))
                            .map(|op| OpenConstantKind::Binary {
                                op,
                                flags: self.parse_const_binary_flags(op),
                            }),
                    },
                };
                if let Some(mut kind) = open {
                    let message = match kind {
                        OpenConstantKind::NoCfi | OpenConstantKind::DsoLocalEquivalent => "",
                        OpenConstantKind::Cast(_) => "expected '(' after constantexpr cast",
                        OpenConstantKind::Binary { .. } => "expected '(' in binary constantexpr",
                        OpenConstantKind::Splat => "expected '(' after vector splat",
                        OpenConstantKind::Ptrauth => "expected '(' in constant ptrauth expression",
                        _ => "expected '(' in constantexpr",
                    };
                    if !message.is_empty() {
                        self.expect_token('(', message)?;
                    }
                    if let OpenConstantKind::Gep { source_ty, .. } = &mut kind {
                        *source_ty = self.parse_type()?;
                        self.expect_token(',', "expected comma after getelementptr's type")?;
                    }
                    self.open_constant(kind, ty, span);
                    return Ok(None);
                }
                let kind = match &*text {
                    "true"
                        if self.module.types.is_valid(ty)
                            && matches!(self.module.types.get(ty), Type::Int(1)) =>
                    {
                        ConstKind::Int(1)
                    }
                    "false"
                        if self.module.types.is_valid(ty)
                            && matches!(self.module.types.get(ty), Type::Int(1)) =>
                    {
                        ConstKind::Int(0)
                    }
                    "null" | "none" | "undef" | "poison" | "zeroinitializer"
                        if !self.is_type_of_keyword(ty, &text) =>
                    {
                        let message = match &*text {
                            "null" => "null must be a pointer type",
                            "none" => "invalid type for none constant",
                            "undef" => "invalid type for undef constant",
                            "poison" => "invalid type for poison constant",
                            _ => "invalid type for null constant",
                        };
                        return Err(self.value_type_error(ty, message, span));
                    }
                    "null" | "none" => ConstKind::Null,
                    "undef" => ConstKind::Undef,
                    "poison" => ConstKind::Poison,
                    // Constant::getNullValue: an integer's null value is
                    // the integer 0, as the bitcode reader builds it, so code
                    // reading an integer constant sees one spelling.
                    "zeroinitializer"
                        if self.module.types.is_valid(ty)
                            && matches!(
                                self.module.types.get(ty),
                                Type::Int(_) | Type::Byte(_)
                            ) =>
                    {
                        ConstKind::Int(0)
                    }
                    "zeroinitializer" => ConstKind::ZeroInitializer,
                    other if is_removed_constexpr(other) => {
                        return Err(Error::parse_at(
                            format!("{other} constexprs are no longer supported"),
                            span,
                        ));
                    }
                    "true" | "false" if self.module.types.is_valid(ty) => {
                        let i1 = self.module.types.int(1);
                        return Err(self.constant_type_mismatch(i1, ty, span));
                    }
                    _ => {
                        return Err(Error::parse_at("expected value token", span));
                    }
                };
                if matches!(kind, ConstKind::ZeroInitializer)
                    && matches!(
                        self.module.types.get(ty),
                        Type::Vector { elem, .. }
                            if matches!(self.module.types.get(*elem), Type::Pointer(_))
                    )
                {
                    return Ok(Some(self.module.const_null(ty)));
                }
                self.module.add_constant(Constant::new(ty, kind))
            }
            TokenKind::Punct(bracket @ ('[' | '<' | '{')) => {
                let opener = match bracket {
                    '[' => AggregateOpener::Array,
                    '{' => AggregateOpener::Struct,
                    _ if self.eat_punct('{') => AggregateOpener::PackedStruct,
                    _ => AggregateOpener::Vector,
                };
                let first = self.peek().span;
                let frame = AggregateFrame::new(ty, opener, span, first);
                self.open_constant(OpenConstantKind::Aggregate(frame), ty, span);
                return Ok(None);
            }
            TokenKind::Local(_) => {
                return Err(self.value_type_error(ty, "invalid use of function-local name", span));
            }
            _ => return Err(Error::parse_at("expected value token", span)),
        }))
    }

    /// Whether `ty` has the value that a keyword such as `null` stands for.
    fn is_type_of_keyword(&self, ty: TypeId, keyword: &str) -> bool {
        match (keyword, self.module.types.get(ty)) {
            ("null", Type::Pointer(_)) => true,
            ("null", _) => false,
            ("none", ty) => matches!(ty, Type::Token),
            (_, Type::Label) => false,
            ("zeroinitializer", Type::Target { name, .. }) => target_has_zero(name),
            _ => self.is_first_class_type(ty),
        }
    }

    /// LLParser::convertValIDToValue's first check.
    #[cold]
    fn function_value_error(&self, ty: TypeId, span: Span) -> Option<Error> {
        matches!(self.module.types.get(ty), Type::Function { .. })
            .then(|| Error::parse_at("functions are not values, refer to them as pointers", span))
    }

    /// The error for a value that no value of type `ty` is written as.
    #[cold]
    fn value_type_error(&self, ty: TypeId, message: &str, span: Span) -> Error {
        self.function_value_error(ty, span)
            .unwrap_or_else(|| Error::parse_at(message, span))
    }

    fn string_constant(&mut self, ty: TypeId, bytes: Cow<'_, [u8]>, span: Span) -> Result<ConstId> {
        self.check_string_constant_type(ty, bytes.len(), span)?;
        // ConstantDataArray::get: all zero is `zeroinitializer`.
        if bytes.iter().all(|byte| *byte == 0) {
            return Ok(self.module.const_zero(ty));
        }
        Ok(self
            .module
            .add_constant(Constant::new(ty, ConstKind::String(bytes.into_owned()))))
    }

    /// LLParser builds `c"..."` as `[N x i8]` (`[N x b8]` for an array of
    /// bytes) and convertValIDToValue checks it against the written type.
    fn check_string_constant_type(&self, ty: TypeId, len: usize, span: Span) -> Result<()> {
        let types = &self.module.types;
        if !types.is_valid(ty) {
            return Ok(());
        }
        let (byte, matches) = match types.get(ty) {
            Type::Array { elem, len: n } => match types.get(*elem) {
                Type::Byte(bits) => (true, *bits == 8 && *n == len as u64),
                Type::Int(bits) => (false, *bits == 8 && *n == len as u64),
                _ => (false, false),
            },
            _ => (false, false),
        };
        if matches {
            return Ok(());
        }
        Err(Error::parse_at(
            format!(
                "constant expression type mismatch: got type '[{len} x {}]' but expected '{}'",
                if byte { "b8" } else { "i8" },
                llparser_type_string(types, ty)
            ),
            span,
        ))
    }

    /// The lanes of a vector type, and whether they are scalable.
    fn vector_width(&self, ty: TypeId) -> Option<(u32, bool)> {
        match self.module.types.get(ty) {
            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
            _ => None,
        }
    }

    fn finish_const_splat(&mut self, ty: TypeId, span: Span, operands: usize) -> Result<ConstId> {
        self.expect_token(')', "expected ')' at end of vector splat")?;
        let [(elem_ty, value)] = self.take_open_operands(operands);
        let Type::Vector { elem, .. } = self.module.types.get(ty) else {
            let message = "vector constant must have vector type";
            return Err(self.value_type_error(ty, message, span));
        };
        if *elem != elem_ty {
            let got = llparser_type_string(&self.module.types, elem_ty);
            let expected = llparser_type_string(&self.module.types, *elem);
            return Err(Error::parse_at(
                format!(
                    "constant expression type mismatch: got type '{got}' but expected '{expected}'"
                ),
                span,
            ));
        }
        Ok(self.const_splat(ty, elem_ty, value))
    }

    /// `ConstantVector::getSplat`: the vector `ty` with `value` in each lane.
    fn const_splat(&mut self, ty: TypeId, elem_ty: TypeId, value: ConstId) -> ConstId {
        let Some((len, scalable)) = self.vector_width(ty) else {
            return value;
        };
        if self.is_zero_constant(value) {
            if matches!(self.module.types.get(elem_ty), Type::Pointer(_)) {
                return self.module.const_null(ty);
            }
            return self.module.const_zero(ty);
        }
        if matches!(self.module.constant(value).kind, ConstKind::Poison) {
            return self.module.const_poison(ty);
        }
        if matches!(self.module.constant(value).kind, ConstKind::Undef) {
            return self.module.const_undef(ty);
        }
        if scalable {
            let poison = self.module.const_poison(ty);
            let i64_ty = self.module.types.int(64);
            let zero = self.module.const_int(i64_ty, 0);
            let insert = self.module.add_constant(Constant::new(
                ty,
                ConstKind::Expr(ConstExpr::InsertElement {
                    vector: Operand::constant(ty, poison),
                    value: Operand::constant(elem_ty, value),
                    index: Operand::constant(i64_ty, zero),
                }),
            ));
            let i32_ty = self.module.types.int(32);
            let mask_ty = self.module.types.vector(i32_ty, len, true);
            let mask = self.module.const_zero(mask_ty);
            let shuffle = self.module.add_constant(Constant::new(
                ty,
                ConstKind::Expr(ConstExpr::ShuffleVector {
                    lhs: Operand::constant(ty, insert),
                    rhs: Operand::constant(ty, poison),
                    mask: Operand::constant(mask_ty, mask),
                }),
            ));
            return shuffle;
        }
        let elems = vec![value; len as usize];
        self.const_aggregate(ty, elems)
    }

    fn finish_const_ptrauth(&mut self, ty: TypeId, span: Span, operands: usize) -> Result<ConstId> {
        let mut operands = self.open_operands.split_off(operands);
        self.expect_token(')', "expected ')' in constant ptrauth expression")?;
        let is_int = |operand: Operand, bits| {
            matches!(self.module.types.get(operand.ty), Type::Int(width) if *width == bits)
                && operand_const_id(operand).is_some_and(|id| {
                    matches!(
                        self.module.constant(id).kind,
                        ConstKind::Int(_) | ConstKind::ZeroInitializer
                    )
                })
        };
        let is_pointer =
            |operand: Operand| matches!(self.module.types.get(operand.ty), Type::Pointer(_));
        let checks = [
            (is_pointer(operands[0]), "base pointer must be a pointer"),
            (is_int(operands[1], 32), "key must be i32 constant"),
            (
                operands.get(2).is_none_or(|&disc| is_int(disc, 64)),
                "integer discriminator must be i64 constant",
            ),
            (
                operands.get(3).is_none_or(|&value| is_pointer(value)),
                "address discriminator must be a pointer",
            ),
            (
                operands.get(4).is_none_or(|&value| is_pointer(value)),
                "deactivation symbol must be a pointer",
            ),
        ];
        if let Some((_, what)) = checks.iter().find(|(valid, _)| !valid) {
            return Err(Error::parse_at(format!("constant ptrauth {what}"), span));
        }
        let pointer = operands[0].ty;
        if self.module.types.is_valid(ty) && ty != pointer {
            return Err(self.constant_type_mismatch(pointer, ty, span));
        }
        let ty = pointer;
        if operands.len() < 3 {
            let i64_ty = self.module.types.int(64);
            let zero = self.module.const_int(i64_ty, 0);
            operands.push(Operand::constant(i64_ty, zero));
        }
        if operands.len() < 4 {
            let ty = self.module.types.pointer();
            let null = self.module.add_constant(Constant::new(ty, ConstKind::Null));
            operands.push(Operand::constant(ty, null));
        }
        let id = self.module.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::Ptrauth { operands }),
        ));
        Ok(id)
    }

    fn finish_const_global_marker(&mut self, ty: TypeId, no_cfi: bool, operands: usize) -> ConstId {
        let [(_, value)] = self.take_open_operands(operands);
        let expr = if no_cfi {
            ConstExpr::NoCfi {
                value: Operand::constant(ty, value),
            }
        } else {
            ConstExpr::DsoLocalEquivalent {
                value: Operand::constant(ty, value),
            }
        };
        self.module
            .add_constant(Constant::new(ty, ConstKind::Expr(expr)))
    }

    fn finish_const_insertelement(
        &mut self,
        result_ty: TypeId,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        self.expect_token(')', "expected ')' in constantexpr")?;
        if self.open_operands.len() - operands != 3 {
            let message = "expected three operands to insertelement";
            return Err(Error::parse_at(message, span));
        }
        let [(vector_ty, vector), (value_ty, value), (index_ty, index)] =
            self.take_open_operands(operands);
        let Some((elem, len, scalable)) = self
            .module
            .types
            .vector_info(vector_ty)
            .filter(|&(elem, ..)| elem == value_ty && self.is_int(index_ty))
        else {
            let message = "invalid insertelement operands";
            return Err(Error::parse_at(message, span));
        };
        if self.module.types.is_valid(result_ty) && result_ty != vector_ty {
            return Err(self.constant_type_mismatch(vector_ty, result_ty, span));
        }
        // `ConstantFoldInsertElementInstruction`.
        let index_value = match self.module.constant(index).kind {
            ConstKind::Int(index) => Some(index),
            ConstKind::ZeroInitializer => Some(0),
            ConstKind::Undef | ConstKind::Poison => {
                return Ok(self.module.const_poison(vector_ty));
            }
            _ => None,
        };
        if self.const_is_zero(value) && self.const_is_zero_vector(vector) {
            return Ok(vector);
        }
        let lanes = match (index_value, &self.module.constant(vector).kind) {
            (Some(index), _) if !scalable && index >= u128::from(len) => {
                return Ok(self.module.const_poison(vector_ty));
            }
            (Some(_), kind) if !scalable && !matches!(kind, ConstKind::Expr(_)) => {
                Some(self.const_vector_lanes(vector, len, elem, span)?)
            }
            _ => None,
        };
        if let (Some(mut lanes), Some(index)) = (lanes, index_value) {
            lanes[index as usize] = value;
            return Ok(self.const_aggregate(vector_ty, lanes));
        }
        Ok(self.module.add_constant(Constant::new(
            vector_ty,
            ConstKind::Expr(ConstExpr::InsertElement {
                vector: Operand::constant(vector_ty, vector),
                value: Operand::constant(value_ty, value),
                index: Operand::constant(index_ty, index),
            }),
        )))
    }

    fn finish_const_shufflevector(
        &mut self,
        result_ty: TypeId,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        self.expect_token(')', "expected ')' in constantexpr")?;
        if self.open_operands.len() - operands != 3 {
            let message = "expected three operands to shufflevector";
            return Err(Error::parse_at(message, span));
        }
        let [(lhs_ty, lhs), (rhs_ty, rhs), (mask_ty, mask)] = self.take_open_operands(operands);
        let actual_ty = self.shuffle_type(lhs_ty, rhs_ty, Operand::constant(mask_ty, mask));
        let vectors = (
            self.module.types.vector_info(lhs_ty),
            self.module.types.vector_info(mask_ty),
        );
        let (
            Some(result_ty_actual),
            (Some((elem, len, scalable)), Some((mask_elem, mask_len, mask_scalable))),
        ) = (actual_ty, vectors)
        else {
            let message = "invalid operands to shufflevector";
            return Err(Error::parse_at(message, span));
        };
        if self.module.types.is_valid(result_ty) && result_ty != result_ty_actual {
            return Err(self.constant_type_mismatch(result_ty_actual, result_ty, span));
        }
        let mask_lanes = self.const_vector_lanes(mask, mask_len, mask_elem, span)?;
        let foldable = |kind: &ConstKind| {
            matches!(
                kind,
                ConstKind::Aggregate(_)
                    | ConstKind::ZeroInitializer
                    | ConstKind::Null
                    | ConstKind::Undef
                    | ConstKind::Poison
            ) || (scalable && matches!(kind, ConstKind::Expr(ConstExpr::InsertElement { .. })))
        };
        if !foldable(&self.module.constant(lhs).kind) || !foldable(&self.module.constant(rhs).kind)
        {
            return Ok(self.module.add_constant(Constant::new(
                result_ty_actual,
                ConstKind::Expr(ConstExpr::ShuffleVector {
                    lhs: Operand::constant(lhs_ty, lhs),
                    rhs: Operand::constant(rhs_ty, rhs),
                    mask: Operand::constant(mask_ty, mask),
                }),
            )));
        }
        let all_undefined = mask_lanes.iter().all(|lane| {
            matches!(
                self.module.constant(*lane).kind,
                ConstKind::Undef | ConstKind::Poison
            )
        });
        if scalable || mask_scalable {
            if all_undefined {
                return Ok(self.module.const_poison(result_ty_actual));
            }
            let zero_mask = mask_lanes
                .iter()
                .all(|lane| matches!(self.module.constant(*lane).kind, ConstKind::Int(0)));
            if zero_mask {
                match self.scalable_lane_zero(lhs) {
                    Some(ConstKind::Poison) => {
                        return Ok(self.module.const_poison(result_ty_actual));
                    }
                    Some(ConstKind::Undef) => {
                        return Ok(self.module.const_undef(result_ty_actual));
                    }
                    Some(ConstKind::ZeroInitializer) => {
                        return Ok(self.module.const_zero(result_ty_actual));
                    }
                    _ => {}
                }
            }
            return Ok(self.module.add_constant(Constant::new(
                result_ty_actual,
                ConstKind::Expr(ConstExpr::ShuffleVector {
                    lhs: Operand::constant(lhs_ty, lhs),
                    rhs: Operand::constant(rhs_ty, rhs),
                    mask: Operand::constant(mask_ty, mask),
                }),
            )));
        }
        let lhs_lanes = self.const_vector_lanes(lhs, len, elem, span)?;
        let rhs_lanes = self.const_vector_lanes(rhs, len, elem, span)?;
        if all_undefined {
            return Ok(self.module.const_poison(result_ty_actual));
        }
        let mut lanes = Vec::with_capacity(mask_len as usize);
        for mask_lane in mask_lanes {
            let lane = match self.module.constant(mask_lane).kind {
                ConstKind::Int(index) => {
                    let index = usize::try_from(index).unwrap_or(usize::MAX);
                    if index >= 2 * len as usize {
                        return Err(Error::parse_at(
                            "shufflevector mask index is out of range",
                            span,
                        ));
                    }
                    if index < len as usize {
                        lhs_lanes[index]
                    } else {
                        rhs_lanes[index - len as usize]
                    }
                }
                ConstKind::Undef | ConstKind::Poison => self.module.const_poison(elem),
                _ => {
                    return Err(Error::parse_at(
                        "shufflevector mask is not a constant integer vector",
                        span,
                    ));
                }
            };
            lanes.push(lane);
        }
        Ok(self.const_aggregate(result_ty_actual, lanes))
    }

    fn const_vector_lanes(
        &mut self,
        vector: ConstId,
        len: u32,
        elem: TypeId,
        span: Span,
    ) -> Result<Vec<ConstId>> {
        match self.module.constant(vector).kind.clone() {
            ConstKind::Aggregate(elems) if elems.len() == len as usize => Ok(elems),
            ConstKind::ZeroInitializer | ConstKind::Null => {
                Ok(vec![self.module.const_null_value(elem); len as usize])
            }
            ConstKind::Undef => Ok(vec![self.module.const_undef(elem); len as usize]),
            ConstKind::Poison => Ok(vec![self.module.const_poison(elem); len as usize]),
            _ => Err(Error::parse_at(
                "unsupported vector constant in a constant expression",
                span,
            )),
        }
    }

    fn finish_const_extractelement(
        &mut self,
        result_ty: TypeId,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        self.expect_token(')', "expected ')' in constantexpr")?;
        if self.open_operands.len() - operands != 2 {
            let message = "expected two operands to extractelement";
            return Err(Error::parse_at(message, span));
        }
        let [(vector_ty, vector), (index_ty, index_id)] = self.take_open_operands(operands);
        let element = self.module.types.vector_element(vector_ty);
        let Some(elem) = element.filter(|_| self.is_int(index_ty)) else {
            let message = "invalid extractelement operands";
            return Err(Error::parse_at(message, span));
        };
        if self.module.types.is_valid(result_ty) && result_ty != elem {
            return Err(self.constant_type_mismatch(elem, result_ty, span));
        }
        Ok(self.module.add_constant(Constant::new(
            elem,
            ConstKind::Expr(ConstExpr::ExtractElement {
                vector: Operand::constant(vector_ty, vector),
                index: Operand::constant(index_ty, index_id),
            }),
        )))
    }

    fn scalable_lane_zero(&self, id: ConstId) -> Option<ConstKind> {
        let mut id = id;
        loop {
            match &self.module.constant(id).kind {
                ConstKind::Expr(ConstExpr::InsertElement {
                    vector,
                    value,
                    index,
                }) => {
                    let OperandKind::Const(index) = index.kind() else {
                        return None;
                    };
                    match self.module.constant(index).kind {
                        ConstKind::Int(0) => {
                            let OperandKind::Const(value) = value.kind() else {
                                return None;
                            };
                            return Some(self.module.constant(value).kind.clone());
                        }
                        ConstKind::Int(_) => {
                            let OperandKind::Const(vector) = vector.kind() else {
                                return None;
                            };
                            id = vector;
                        }
                        _ => return None,
                    }
                }
                kind => return Some(kind.clone()),
            }
        }
    }

    /// `Constant::isNullValue` for a vector.
    fn const_is_zero_vector(&self, id: ConstId) -> bool {
        match &self.module.constant(id).kind {
            ConstKind::Aggregate(lanes) => lanes.iter().all(|&lane| self.const_is_zero(lane)),
            ConstKind::Expr(_) => false,
            _ => self.const_is_zero(id),
        }
    }

    fn const_is_zero(&self, id: ConstId) -> bool {
        match self.module.constant(id).kind {
            ConstKind::Int(0) | ConstKind::ZeroInitializer => true,
            ConstKind::Float(bits) => bits == 0,
            ConstKind::Float128(bits) => bits == 0,
            ConstKind::Null => true,
            _ => false,
        }
    }

    /// The name of a global value has to come next. Another value gives
    /// `message`, and anything else its own error.
    #[inline(always)]
    fn require_global_name(&mut self, message: &str) -> Result<()> {
        if matches!(self.peek_kind(), TokenKind::Global(_)) {
            return Ok(());
        }
        let span = self.peek().span;
        self.skip_value()?;
        Err(Error::parse_at(message, span))
    }

    /// `LLParser::parseValID` where only a name is right: skips any value.
    #[cold]
    fn skip_value(&mut self) -> Result<()> {
        if self.is_label_start() {
            return Err(self.error("expected value token"));
        }
        match self.peek_kind() {
            TokenKind::Global(_)
            | TokenKind::Local(_)
            | TokenKind::Int(_)
            | TokenKind::WideInt(_)
            | TokenKind::CStr(_) => {}
            TokenKind::Float(text) if is_double_bits(text) => {}
            TokenKind::Float(_) => {
                return Err(self.error("unexpected floating-point literal"));
            }
            TokenKind::Ident(text)
                if matches!(
                    &**text,
                    "true" | "false" | "null" | "none" | "undef" | "poison" | "zeroinitializer"
                ) => {}
            _ => {
                let ty = self.module.types.pointer();
                self.parse_constant(ty)?;
                return Ok(());
            }
        }
        self.advance();
        Ok(())
    }

    fn parse_const_blockaddress(&mut self, result_ty: TypeId, span: Span) -> Result<ConstId> {
        self.expect_token('(', "expected '(' in block address expression")?;
        let name_span = self.peek().span;
        let name = match self.peek_kind() {
            TokenKind::Global(_) => {
                let (name, _, quoted) = self.expect_global()?;
                Some(self.reference_symbol(&name, quoted, name_span)?)
            }
            _ => {
                self.skip_value()?;
                None
            }
        };
        self.expect_token(',', "expected comma in block address expression")?;
        let label_span = self.peek().span;
        let label = match self.peek_kind() {
            TokenKind::Local(_) => {
                let (name, numeric, _) = self.expect_local()?;
                Some((self.local_reference_symbol(&name, numeric), name, numeric))
            }
            _ => {
                self.skip_value()?;
                None
            }
        };
        self.expect_token(')', "expected ')' in block address expression")?;
        let Some(symbol) = name else {
            let message = "expected function name in blockaddress";
            return Err(Error::parse_at(message, name_span));
        };
        let Some((label, label_name, is_number)) = label else {
            let message = "expected basic block name in blockaddress";
            return Err(Error::parse_at(message, label_span));
        };
        if self.metadata_only {
            // The functions are in the other part of the module.
            let message = "blockaddress in a metadata block";
            return Err(Error::parse_at(message, span));
        }

        let module = &self.module;
        let is_variable = |id| module.types.is_valid(module.globals[id].ty);
        if module.global_named(symbol).is_some_and(is_variable) {
            let message = "expected function name in blockaddress";
            return Err(Error::parse_at(message, name_span));
        }
        let function = self.module.function_or_insert(symbol);
        let own = self.current_function == Some(function);
        let is_forward = !own
            && (self.module.functions[function].is_placeholder
                || self.implicit_functions.contains_key(&function));
        if is_forward {
            let place = (name_span, label, label_span);
            return self.forward_block_address(function, place, result_ty, span);
        }
        if !own && self.module.functions[function].is_declaration {
            return Err(Error::parse_at(BLOCK_ADDRESS_OF_DECLARATION, name_span));
        }
        let own_block = own.then(|| self.block_ids.get(label)).flatten();
        let block = match own_block {
            Some(block) => block,
            // The instruction being read names a block that is not known yet.
            None if own && self.local_lookup(&label_name, is_number).is_none() => {
                BlockId::from_raw(0)
            }
            None if own => return Err(Error::parse_at(NOT_A_BASIC_BLOCK, label_span)),
            None => self.defined_block(function, label, is_number, label_span)?,
        };
        let addrspace = self.module.functions[function].addrspace;
        let ty = self.module.types.pointer_in(addrspace);
        if ty != result_ty {
            return Err(self.constant_type_mismatch(ty, result_ty, span));
        }
        let kind = ConstKind::BlockAddress { function, block };
        let constant = self.module.add_constant(Constant::new(ty, kind));
        if own && own_block.is_none() {
            self.own_block_addresses.push((constant, label, label_span));
        }
        Ok(constant)
    }

    /// The constant for a block of a function that has no body so far. The
    /// first use of the block decides the type, which the function confirms.
    fn forward_block_address(
        &mut self,
        function: FuncId,
        (name_span, label, label_span): (Span, Symbol, Span),
        result_ty: TypeId,
        span: Span,
    ) -> Result<ConstId> {
        let forward = self
            .forward_block_addresses
            .entry(function)
            .or_insert_with(|| ForwardBlockAddresses {
                span: name_span,
                blocks: Vec::new(),
                index: FastHashMap::default(),
            });
        if let Some(&index) = forward.index.get(&label) {
            let constant = forward.blocks[index].constant;
            let ty = self.module.constants[constant].ty;
            if ty != result_ty {
                return Err(self.constant_type_mismatch(ty, result_ty, span));
            }
            return Ok(constant);
        }
        if !matches!(self.module.types.get(result_ty), Type::Pointer(_)) {
            let ty = llparser_type_string(&self.module.types, result_ty);
            let message = format!("type of blockaddress must be a pointer and not '{ty}'");
            return Err(Error::parse_at(message, span));
        }
        let kind = ConstKind::BlockAddress {
            function,
            block: BlockId::from_raw(0),
        };
        let constant = self.module.add_constant(Constant::new(result_ty, kind));
        forward.index.insert(label, forward.blocks.len());
        forward.blocks.push(ForwardBlockAddress {
            constant,
            name: label,
            span: label_span,
        });
        Ok(constant)
    }

    /// The block of a function whose body was parsed.
    fn defined_block(
        &mut self,
        function: FuncId,
        label: Symbol,
        is_number: bool,
        span: Span,
    ) -> Result<BlockId> {
        let blocks = &self.module.functions[function].blocks;
        let names = self.block_names.entry(function).or_insert_with(|| {
            let named = blocks.iter();
            named
                .filter_map(|(id, block)| Some((block.name()?, id)))
                .collect()
        });
        // A numbered block is known here: divergence D-0046. The entry block has
        // no address.
        let entry = self.module.functions[function].entry();
        let block = names.get(&label).copied();
        block
            .filter(|_| !is_number || block != entry)
            .ok_or_else(|| {
                let message = if is_number {
                    "cannot take address of numeric label after the function is defined"
                } else {
                    NOT_A_BASIC_BLOCK
                };
                Error::parse_at(message, span)
            })
    }

    fn parse_gep_flags(&mut self) -> u32 {
        let mut flags = 0;
        loop {
            if self.eat_ident("inbounds") {
                flags |= 0b011;
            } else if self.eat_ident("nusw") {
                flags |= 0b010;
            } else if self.eat_ident("nuw") {
                flags |= 0b100;
            } else {
                break;
            }
        }
        flags
    }

    /// The type of one lane of a vector, or the type itself.
    fn scalar_type(&self, ty: TypeId) -> &Type {
        let types = &self.module.types;
        match types.get(ty) {
            Type::Vector { elem, .. } => types.get(*elem),
            scalar => scalar,
        }
    }

    fn is_int(&self, ty: TypeId) -> bool {
        matches!(self.module.types.get(ty), Type::Int(_))
    }

    fn is_int_or_vector(&self, ty: TypeId) -> bool {
        matches!(self.scalar_type(ty), Type::Int(_))
    }

    fn is_float_or_vector(&self, ty: TypeId) -> bool {
        matches!(self.scalar_type(ty), Type::Float(_))
    }

    /// Whether `ty` is a pointer or a vector of pointers.
    fn is_pointer_or_vector(&self, ty: TypeId) -> bool {
        let types = &self.module.types;
        match types.get(ty) {
            Type::Pointer(_) => true,
            Type::Vector { elem, .. } => matches!(types.get(*elem), Type::Pointer(_)),
            _ => false,
        }
    }

    /// Reads a constant getelementptr up to its `(`.
    fn open_const_gep(&mut self) -> Result<OpenConstantKind> {
        let flags = self.parse_gep_flags();
        let inrange = if self.eat_ident("inrange") {
            self.expect_token('(', "expected '('")?;
            let lower = self.expect_inrange_bound()?;
            self.expect_token(',', "expected ','")?;
            let upper = self.expect_inrange_bound()?;
            self.expect_token(')', "expected ')'")?;
            Some((lower, upper))
        } else {
            None
        };
        Ok(OpenConstantKind::Gep {
            flags,
            inrange,
            source_ty: INVALID_TYPE,
        })
    }

    fn expect_inrange_bound(&mut self) -> Result<i128> {
        let token = self.take();
        match apsint(&token) {
            Some((value, _, _)) => Ok(value as i128),
            None => Err(Error::parse_at("expected integer", token.span)),
        }
    }

    /// What a getelementptr with indices steps through needs a size.
    fn check_gep_base(&self, source_ty: TypeId, span: Span) -> Result<()> {
        if self.module.is_sized_type(source_ty) {
            return Ok(());
        }
        Err(Error::parse_at(
            "base element of getelementptr must be sized",
            span,
        ))
    }

    /// Checks one more index of a getelementptr with `width` lanes so far, or
    /// `None` for a scalar, and returns the lanes it has then.
    fn check_gep_index(
        &self,
        ty: TypeId,
        width: Option<(u32, bool)>,
        span: Span,
    ) -> Result<Option<(u32, bool)>> {
        let (elem, lanes) = match self.module.types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => (*elem, Some((*len, *scalable))),
            _ => (ty, None),
        };
        if !matches!(self.module.types.get(elem), Type::Int(_)) {
            let message = "getelementptr index must be an integer";
            return Err(Error::parse_at(message, span));
        }
        if lanes.is_some() && width.is_some() && lanes != width {
            let message = "getelementptr vector index has a wrong number of elements";
            return Err(Error::parse_at(message, span));
        }
        Ok(lanes.or(width))
    }

    /// `LLParser::checkGEPIndices`: the indices step through the type, and
    /// not into a vector whose elements are not whole bytes.
    fn check_gep_indices(
        &self,
        source_ty: TypeId,
        ptr_ty: TypeId,
        indices: &[GepIndex],
        span: Span,
    ) -> Result<()> {
        let types = &self.module.types;
        // One index steps over the whole type.
        let [_, steps @ ..] = indices else {
            return Ok(());
        };
        if steps.is_empty() {
            return Ok(());
        }
        if !crate::verify::gep_indices_are_valid(&self.module, source_ty, ptr_ty, indices) {
            return Err(Error::parse_at("invalid getelementptr indices", span));
        }
        let mut current = source_ty;
        for step in steps {
            current = match types.get(current) {
                Type::Array { elem, .. } => *elem,
                Type::Vector { elem, .. } => {
                    let bits = match types.get(*elem) {
                        Type::Pointer(addrspace) => Some(self.module.pointer_bits(*addrspace)),
                        elem => elem.int_bits().map(u64::from),
                    };
                    if bits.is_some_and(|bits| bits % 8 != 0) {
                        return Err(Error::parse_at(
                            "getelementptr into vector with non-byte-addressable element type",
                            span,
                        ));
                    }
                    *elem
                }
                Type::Struct { fields, .. } => {
                    let field = crate::verify::gep_struct_index(&self.module, &step.value)
                        .and_then(|index| fields.get(usize::try_from(index).ok()?));
                    match field {
                        Some(field) => *field,
                        None => return Ok(()),
                    }
                }
                _ => return Ok(()),
            };
        }
        Ok(())
    }

    fn finish_const_gep(
        &mut self,
        result_ty: TypeId,
        flags: u32,
        inrange: Option<(i128, i128)>,
        source_ty: TypeId,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        self.expect_token(')', "expected ')' in constantexpr")?;
        let base = self.open_operands.get(operands).copied();
        let Some(ptr) = base.filter(|base| self.is_pointer_or_vector(base.ty)) else {
            let message = "base of getelementptr must be a pointer";
            return Err(Error::parse_at(message, span));
        };
        let mut indices: Vec<GepIndex> = self
            .open_operands
            .drain(operands..)
            .skip(1)
            .map(|value| GepIndex {
                ty: value.ty,
                value,
            })
            .collect();
        let inrange = match inrange {
            Some((lower, upper)) => {
                // The bounds have the width of an index.
                let types = &self.module.types;
                let scalar = match types.get(ptr.ty) {
                    Type::Vector { elem, .. } => types.get(*elem),
                    scalar => scalar,
                };
                let bits = match scalar {
                    Type::Pointer(addrspace) => self.module.address_bits(*addrspace),
                    _ => 64,
                };
                let unused = 128 - bits.clamp(1, 128) as u32;
                let wrap = |bound: i128| bound << unused >> unused;
                let (lower, upper) = (wrap(lower), wrap(upper));
                if lower >= upper {
                    let message = "expected end to be larger than start";
                    return Err(Error::parse_at(message, span));
                }
                Some((lower, upper))
            }
            None => None,
        };
        let base_width = self.vector_width(ptr.ty);
        let mut width = base_width;
        for index in &indices {
            width = self.check_gep_index(index.ty, width, span)?;
        }
        if let Some((_, true)) = width {
            // C++ has no such constant and asserts (divergence D-0035).
            let message = "constant getelementptr cannot make a scalable vector";
            return Err(Error::parse_at(message, span));
        }
        if !indices.is_empty() {
            self.check_gep_base(source_ty, span)?;
        }
        if self.module.is_scalable_type(source_ty) {
            return Err(Error::parse_at(
                "invalid base element for constant getelementptr",
                span,
            ));
        }
        self.check_gep_indices(source_ty, ptr.ty, &indices, span)?;
        let ty = match width {
            Some((len, scalable)) if base_width.is_none() => {
                self.module.types.vector(ptr.ty, len, scalable)
            }
            _ => ptr.ty,
        };
        if self.module.types.is_valid(result_ty) && result_ty != ty {
            return Err(self.constant_type_mismatch(ty, result_ty, span));
        }
        let result_ty = ty;
        let ptr_const = operand_const_id(ptr).expect("a constant's operands are constants");
        // ConstantFoldGetElementPtr, which keeps an `inrange`.
        let no_offset = |index: &GepIndex| match index.value.kind() {
            OperandKind::Const(id) => matches!(
                self.module.constant(id).kind,
                ConstKind::Int(0)
                    | ConstKind::ZeroInitializer
                    | ConstKind::Undef
                    | ConstKind::Poison
            ),
            _ => false,
        };
        if indices.is_empty() || inrange.is_none() && indices.iter().all(no_offset) {
            return Ok(if base_width.is_none() && width.is_some() {
                self.const_splat(result_ty, ptr.ty, ptr_const)
            } else {
                ptr_const
            });
        }
        self.module
            .normalize_gep_indices(source_ty, result_ty, &mut indices);
        Ok(self.module.add_constant(Constant::new(
            result_ty,
            ConstKind::Expr(ConstExpr::Gep(Box::new(GepExpr {
                flags,
                inrange,
                source_ty,
                ptr,
                indices,
            }))),
        )))
    }

    fn parse_const_binary_flags(&mut self, op: BinOp) -> u32 {
        let mut flags = 0;
        if matches!(op, BinOp::Add | BinOp::Sub) {
            flags |= u32::from(self.eat_ident("nuw"));
            if self.eat_ident("nsw") {
                flags |= 2 | u32::from(self.eat_ident("nuw"));
            }
        }
        flags
    }

    fn finish_const_binary(
        &mut self,
        result_ty: TypeId,
        op: BinOp,
        flags: u32,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        self.expect_token(')', "expected ')' in binary constantexpr")?;
        let [(lhs_ty, lhs), (rhs_ty, rhs)] = self.take_open_operands(operands);
        if lhs_ty != rhs_ty {
            let message = "operands of constexpr must have same type";
            return Err(Error::parse_at(message, span));
        }
        if !self.is_int_or_vector(lhs_ty) {
            let message = "constexpr requires integer or integer vector operands";
            return Err(Error::parse_at(message, span));
        }
        if self.module.types.is_valid(result_ty) && lhs_ty != result_ty {
            return Err(self.constant_type_mismatch(lhs_ty, result_ty, span));
        }
        Ok(self.module.add_constant(Constant::new(
            lhs_ty,
            ConstKind::Expr(ConstExpr::Binary {
                op,
                lhs: Operand::constant(lhs_ty, lhs),
                rhs: Operand::constant(rhs_ty, rhs),
                flags,
            }),
        )))
    }

    fn finish_const_cast(
        &mut self,
        result_ty: TypeId,
        op: CastOp,
        span: Span,
        operands: usize,
    ) -> Result<ConstId> {
        let [(value_ty, value)] = self.take_open_operands(operands);
        self.expect_word("to", "expected 'to' in constantexpr cast")?;
        let declared_ty = self.parse_type()?;
        self.expect_token(')', "expected ')' at end of constantexpr cast")?;
        // At the constant expression's keyword, like LLParser's ID.Loc.
        self.check_cast(op, value_ty, declared_ty, span)?;
        let result_ty = if self.module.types.is_valid(result_ty) {
            if declared_ty != result_ty {
                return Err(self.constant_type_mismatch(declared_ty, result_ty, span));
            }
            result_ty
        } else {
            declared_ty
        };
        Ok(self.module.add_constant(Constant::new(
            result_ty,
            ConstKind::Expr(ConstExpr::Cast {
                op,
                value: Operand::constant(value_ty, value),
            }),
        )))
    }

    /// `Type::isAggregateType`.
    fn is_aggregate_type(&self, ty: TypeId) -> bool {
        matches!(
            self.module.types.get(ty),
            Type::Struct { .. } | Type::Array { .. }
        )
    }

    fn check_cast(&self, op: CastOp, from: TypeId, to: TypeId, span: Span) -> Result<()> {
        if crate::verify::cast_is_valid(&self.module, op, from, to) {
            return Ok(());
        }
        Err(Error::parse_at(
            format!(
                "invalid cast opcode for cast from '{}' to '{}'",
                llparser_type_string(&self.module.types, from),
                llparser_type_string(&self.module.types, to)
            ),
            span,
        ))
    }

    fn const_aggregate(&mut self, ty: TypeId, elems: Vec<ConstId>) -> ConstId {
        self.const_aggregate_created(ty, elems).0
    }

    fn const_aggregate_created(&mut self, ty: TypeId, elems: Vec<ConstId>) -> (ConstId, bool) {
        let vector_of_pointers = matches!(
            self.module.types.get(ty),
            Type::Vector { elem, .. } if matches!(self.module.types.get(*elem), Type::Pointer(_))
        );
        if vector_of_pointers
            && !elems.is_empty()
            && elems.iter().all(|elem| {
                matches!(
                    self.module.constant(*elem).kind,
                    ConstKind::Null | ConstKind::ZeroInitializer
                )
            })
        {
            return (self.module.const_null(ty), false);
        }
        // ConstantStruct, ConstantArray and ConstantVector::get: all poison
        // is poison and all undef is undef; a mix of the two stays.
        let uniform = elems.first().is_some_and(|first| {
            let kind = &self.module.constant(*first).kind;
            matches!(kind, ConstKind::Undef | ConstKind::Poison)
                && elems[1..]
                    .iter()
                    .all(|elem| self.module.constant(*elem).kind == *kind)
        });
        if uniform {
            return match self.module.constant(elems[0]).kind {
                ConstKind::Poison => (self.module.const_poison(ty), false),
                _ => (self.module.const_undef(ty), false),
            };
        }
        if !elems.is_empty() && elems.iter().all(|elem| self.is_zero_constant(*elem)) {
            (self.module.const_zero(ty), false)
        } else {
            self.module.const_aggregate_created(ty, elems)
        }
    }

    fn is_zero_constant(&mut self, id: ConstId) -> bool {
        if let Some(&zero) = self.zero_constants.get(&id) {
            return zero;
        }
        let mut stack = vec![(id, false)];
        while let Some((current, expanded)) = stack.pop() {
            if self.zero_constants.contains_key(&current) {
                continue;
            }
            let zero =
                match &self.module.constant(current).kind {
                    ConstKind::Int(0)
                    | ConstKind::Float(0)
                    | ConstKind::Float128(0)
                    | ConstKind::Null
                    | ConstKind::ZeroInitializer => Some(true),
                    ConstKind::Aggregate(elems) => {
                        if expanded {
                            Some(elems.iter().all(|elem| {
                                self.zero_constants.get(elem).copied().unwrap_or(false)
                            }))
                        } else {
                            stack.push((current, true));
                            for elem in elems.iter().rev() {
                                stack.push((*elem, false));
                            }
                            None
                        }
                    }
                    _ => Some(false),
                };
            if let Some(zero) = zero {
                self.zero_constants.insert(current, zero);
            }
        }
        self.zero_constants.get(&id).copied().unwrap_or(false)
    }

    /// LLParser's checks on a parsed aggregate: parseValID's element checks,
    /// then convertValIDToValue's against the written type.
    fn check_aggregate_frame(&self, frame: &AggregateFrame) -> Result<()> {
        let types = &self.module.types;
        let len = frame.values.len();
        match frame.opener {
            AggregateOpener::Array | AggregateOpener::Vector => {
                let vector = matches!(frame.opener, AggregateOpener::Vector);
                let Some(first_ty) = frame.first_ty else {
                    if vector {
                        return Err(Error::parse_at(
                            "constant vector must not be empty",
                            frame.open,
                        ));
                    }
                    if !matches!(types.get(frame.ty), Type::Array { len: 0, .. }) {
                        let message = "invalid empty array initializer";
                        return Err(self.value_type_error(frame.ty, message, frame.open));
                    }
                    return Ok(());
                };
                if vector
                    && !matches!(
                        types.get(first_ty),
                        Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_)
                    )
                {
                    return Err(Error::parse_at(
                        "vector elements must have integer, byte, pointer or floating point type",
                        frame.first,
                    ));
                }
                if let Some(index) = frame.mismatch {
                    // LLParser's message has no closing quote.
                    return Err(Error::parse_at(
                        format!(
                            "{} element #{index} is not of type '{}",
                            if vector { "vector" } else { "array" },
                            llparser_type_string(types, first_ty)
                        ),
                        frame.first,
                    ));
                }
                let matches = match types.get(frame.ty) {
                    Type::Array { elem, len: n } => {
                        !vector && *elem == first_ty && *n == len as u64
                    }
                    Type::Vector {
                        elem,
                        len: n,
                        scalable,
                    } => vector && !*scalable && *elem == first_ty && *n as usize == len,
                    _ => false,
                };
                if !matches {
                    let got = if vector {
                        format!("<{len} x {}>", types.display(first_ty))
                    } else {
                        format!("[{len} x {}]", types.display(first_ty))
                    };
                    let message = format!(
                        "constant expression type mismatch: got type '{got}' but expected '{}'",
                        llparser_type_string(types, frame.ty)
                    );
                    return Err(self.value_type_error(frame.ty, &message, frame.open));
                }
            }
            AggregateOpener::Struct | AggregateOpener::PackedStruct => {
                let Some((fields, packed)) = types.struct_body(frame.ty) else {
                    let message = "constant expression type mismatch";
                    return Err(self.value_type_error(frame.ty, message, frame.open));
                };
                if fields.len() != len {
                    return Err(Error::parse_at(
                        "initializer with struct type has wrong # elements",
                        frame.open,
                    ));
                }
                if packed != matches!(frame.opener, AggregateOpener::PackedStruct) {
                    return Err(Error::parse_at(
                        "packed'ness of initializer and type don't match",
                        frame.open,
                    ));
                }
                if let Some(index) = frame.mismatch {
                    return Err(Error::parse_at(
                        format!(
                            "element {index} of struct initializer doesn't match struct element type"
                        ),
                        frame.open,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Reads the end of an aggregate and builds it. LLParser's parseValID and
    /// convertValIDToValue parse each element with its own written type and
    /// check the built aggregate when it closes; the errors and their order
    /// match. The end of an aggregate without elements has been read.
    fn finish_aggregate_constant(&mut self, frame: AggregateFrame) -> Result<ConstId> {
        if !frame.values.is_empty() {
            self.expect_punct(frame.close())?;
            if matches!(frame.opener, AggregateOpener::PackedStruct) {
                self.expect_punct('>')?;
            }
        }
        self.check_aggregate_frame(&frame)?;
        let (id, created) = match (frame.opener, frame.values.is_empty()) {
            (AggregateOpener::Array, true) => (self.module.const_poison(frame.ty), false),
            (AggregateOpener::Vector, true) => (self.module.const_undef(frame.ty), false),
            (AggregateOpener::Struct | AggregateOpener::PackedStruct, true) => {
                (self.module.const_zero(frame.ty), false)
            }
            (_, false) => self.const_aggregate_created(frame.ty, frame.values),
        };
        if created {
            self.record_aggregate_uses(id);
        }
        Ok(id)
    }

    fn parse_value(&mut self, function: &mut Function, ty: TypeId) -> Result<Operand> {
        let operand = self.parse_value_inner(function, ty)?;
        self.record_operand_use(operand)?;
        Ok(operand)
    }

    fn parse_value_inner(&mut self, function: &mut Function, ty: TypeId) -> Result<Operand> {
        if matches!(self.peek_kind(), TokenKind::Local(_)) {
            let (name, numeric, span) = self.expect_local()?;
            let local = self
                .local_lookup(&name, numeric)
                .ok_or_else(|| self.error(format!("use of undefined local value %{name}")))?;
            let local_ty = function.local_type(local);
            if local_ty == INVALID_TYPE {
                function.set_local_type(local, ty);
                return Ok(Operand::local(ty, local));
            }
            if local_ty != ty {
                return Err(self.local_type_error(&name, local_ty, ty, span));
            }
            return Ok(Operand::local(local_ty, local));
        }
        if matches!(self.peek_kind(), TokenKind::Global(_)) {
            let (name, span, quoted) = self.expect_global()?;
            let symbol = self.reference_symbol(&name, quoted, span)?;
            self.check_global_reference(symbol, ty, span)?;
            if let Some(id) = self.module.global_named(symbol)
                && self.module.types.is_valid(self.module.globals[id].ty)
            {
                return Ok(Operand::global(ty, id));
            }
            if self.module.name(symbol).starts_with("llvm.")
                && self
                    .module
                    .function_named(symbol)
                    .is_none_or(|id| self.module.functions[id].is_placeholder)
            {
                self.intrinsic_non_callee.entry(symbol).or_insert(span);
            }
            return Ok(if let Some(id) = self.module.function_named(symbol) {
                Operand::function(ty, id)
            } else {
                let id = self.module.global_or_insert(symbol);
                Operand::global(ty, id)
            });
        }
        let id = self.parse_constant(ty)?;
        Ok(Operand::constant(ty, id))
    }

    fn parse_value_forward(&mut self, function: &mut Function, ty: TypeId) -> Result<Operand> {
        if matches!(self.peek_kind(), TokenKind::Local(_)) {
            let (name, numeric, span) = self.expect_local()?;
            let local = match self.local_lookup(&name, numeric) {
                Some(local) => local,
                None => match self.forward_value(function, name.clone(), numeric, ty, span)? {
                    Some(local) => local,
                    None => return Ok(self.block_as_operand(ty, span)),
                },
            };
            if numeric {
                function.set_local_name_is_slot(local, true);
            }
            let local_ty = function.local_type(local);
            let local_ty = if local_ty == INVALID_TYPE {
                function.set_local_type(local, ty);
                ty
            } else {
                if local_ty != ty {
                    return Err(self.local_type_error(&name, local_ty, ty, span));
                }
                local_ty
            };
            let operand = Operand::local(local_ty, local);
            self.record_operand_use(operand)?;
            return Ok(operand);
        }
        self.parse_value(function, ty)
    }

    /// PerFunctionState::getVal for a name that is not known yet, or that a
    /// block has: `None` for a block when `ty` is `label`.
    fn forward_value(
        &mut self,
        function: &mut Function,
        name: Cow<'a, str>,
        numeric: bool,
        ty: TypeId,
        span: Span,
    ) -> Result<Option<LocalId>> {
        self.resolve_own_block_addresses(function)?;
        if let Some(error) = self.function_value_error(ty, span) {
            return Err(error);
        }
        let symbol = self.local_reference_symbol(&name, numeric);
        let is_label = matches!(self.module.types.get(ty), Type::Label);
        if self.block_ids.contains(symbol) {
            if is_label {
                return Ok(None);
            }
            let expected = llparser_type_string(&self.module.types, ty);
            return Err(Error::parse_at(
                format!("'%{name}' defined with type 'label' but expected '{expected}'"),
                span,
            ));
        }
        if is_label {
            self.add_forward_block(function, symbol, span);
            return Ok(None);
        }
        if !self.is_first_class_type(ty) {
            return Err(Error::parse_at(
                "invalid use of a non-first-class type",
                span,
            ));
        }
        let local = function.forward_local(symbol, ty);
        self.local_bind(name, numeric, local);
        self.saw_forward_local = true;
        self.forward_locals.push((local, span));
        Ok(Some(local))
    }

    /// A block where an instruction takes a value. C++ rejects that in the
    /// verifier if not before; so does [`Self::check_undefined_values`].
    #[cold]
    fn block_as_operand(&mut self, label: TypeId, span: Span) -> Operand {
        self.block_operand.get_or_insert(span);
        Operand::constant(label, self.module.const_undef(label))
    }

    /// LLParser::checkValidVariableType.
    #[cold]
    fn local_type_error(&self, name: &str, actual: TypeId, ty: TypeId, span: Span) -> Error {
        if let Some(error) = self.function_value_error(ty, span) {
            return error;
        }
        if matches!(self.module.types.get(ty), Type::Label) {
            return Error::parse_at(format!("'%{name}' is not a basic block"), span);
        }
        Error::parse_at(
            format!(
                "'%{name}' defined with type '{}' but expected '{}'",
                llparser_type_string(&self.module.types, actual),
                llparser_type_string(&self.module.types, ty)
            ),
            span,
        )
    }

    fn add_forward_block(&mut self, function: &mut Function, name: Symbol, span: Span) -> BlockId {
        let block = function.add_block_placeholder(name);
        self.block_ids.insert(name, block);
        self.forward_blocks.push((block, span));
        block
    }

    /// PerFunctionState::finishFunction: the smallest name that was used and
    /// never defined, or the smallest number.
    fn check_undefined_values(&self, function: &Function) -> Result<()> {
        let locals = self
            .forward_locals
            .iter()
            .filter(|(local, _)| function.local(*local).def().is_none())
            .map(|&(local, span)| (function.local(local).name(), span));
        let blocks = self
            .forward_blocks
            .iter()
            .filter(|(block, _)| !function.blocks[*block].is_defined())
            .map(|&(block, span)| (function.blocks[block].name(), span));
        let undefined = locals
            .chain(blocks)
            .filter_map(|(symbol, span)| Some((self.module.name(symbol?), span)))
            .min_by_key(
                |(name, _)| match name.strip_prefix(crate::function::LOCAL_SLOT_PREFIX) {
                    Some(slot) => (true, slot.parse::<u32>().unwrap_or(u32::MAX), *name),
                    None => (false, 0, *name),
                },
            );
        if let Some((name, span)) = undefined {
            let name = name.trim_start_matches(crate::function::LOCAL_SLOT_PREFIX);
            return Err(Error::parse_at(
                format!("use of undefined value '%{name}'"),
                span,
            ));
        }
        match self.block_operand {
            Some(span) => Err(Error::parse_at("basic block used as a value", span)),
            None => Ok(()),
        }
    }

    /// LLParser::parseTypeAndBasicBlock.
    fn parse_block_ref(&mut self, function: &mut Function) -> Result<BlockId> {
        if self.eat_ident("label") {
            self.parse_block_value(function)
        } else {
            self.parse_other_block_ref(function)
        }
    }

    /// Another type than the keyword `label`: that is an error, but for a name
    /// of `label`.
    #[cold]
    fn parse_other_block_ref(&mut self, function: &mut Function) -> Result<BlockId> {
        let span = self.peek().span;
        let ty = self.parse_type()?;
        if matches!(self.module.types.get(ty), Type::Label) {
            return self.parse_block_value(function);
        }
        self.parse_value_forward(function, ty)?;
        Err(Error::parse_at("expected a basic block", span))
    }

    /// LLParser::parseValue for the type `label`.
    fn parse_block_value(&mut self, function: &mut Function) -> Result<BlockId> {
        if !matches!(self.peek_kind(), TokenKind::Local(_)) {
            return Err(self.other_block_value(function));
        }
        let (name, numeric, span) = self.expect_local()?;
        let symbol = self.local_reference_symbol(&name, numeric);
        if !self.block_ids.contains(symbol) {
            self.resolve_own_block_addresses(function)?;
        }
        if let Some(block) = self.block_ids.get(symbol) {
            return Ok(block);
        }
        if self.local_lookup(&name, numeric).is_some() {
            return Err(Error::parse_at(
                format!("'%{name}' is not a basic block"),
                span,
            ));
        }
        Ok(self.add_forward_block(function, symbol, span))
    }

    /// The error for what follows `label` and names no block.
    #[cold]
    fn other_block_value(&mut self, function: &mut Function) -> Error {
        // Type suffixes, which `label` cannot have.
        if self.at_punct('*') {
            return self.error("basic block pointers are invalid");
        }
        if self.at_punct('(') {
            return self.error("invalid function return type");
        }
        let span = self.peek().span;
        let label = self.module.types.intern(Type::Label);
        match self.parse_value(function, label) {
            Err(error) => error,
            Ok(_) => Error::parse_at("expected a basic block", span),
        }
    }

    /// The pointer type of the callee of a call that names `addrspace`.
    fn callee_type(&mut self, addrspace: Option<u32>) -> TypeId {
        let addrspace = addrspace.unwrap_or_else(|| self.program_address_space());
        self.module.types.pointer_in(addrspace)
    }

    /// Checks the callee of a call that names `addrspace`: its type is a
    /// pointer to that address space.
    fn check_callee_type(
        &mut self,
        function: &Function,
        callee: Operand,
        addrspace: Option<u32>,
        span: Span,
    ) -> Result<()> {
        match callee.kind() {
            OperandKind::Function(id) => {
                let ty = self.callee_type(addrspace);
                self.check_global_reference(self.module.functions[id].name, ty, span)?;
            }
            OperandKind::Global(id) => {
                let ty = self.callee_type(addrspace);
                self.check_global_reference(self.module.globals[id].name, ty, span)?;
            }
            OperandKind::Local(local) => {
                let ty = self.callee_type(addrspace);
                if callee.ty != ty {
                    let types = &self.module.types;
                    let name = function.local_name(local);
                    let name = name.map_or("", |name| self.module.name(name));
                    return Err(Error::parse_at(
                        format!(
                            "'%{}' defined with type '{}' but expected '{}'",
                            name.strip_prefix(LOCAL_SLOT_PREFIX).unwrap_or(name),
                            llparser_type_string(types, callee.ty),
                            llparser_type_string(types, ty)
                        ),
                        span,
                    ));
                }
            }
            OperandKind::Const(id) => {
                if !matches!(self.module.constant(id).kind, ConstKind::InlineAsm { .. }) {
                    self.check_operand_callee_addrspace(callee, addrspace, span)?;
                }
            }
            _ => self.check_operand_callee_addrspace(callee, addrspace, span)?,
        }
        Ok(())
    }

    fn check_operand_callee_addrspace(
        &mut self,
        callee: Operand,
        addrspace: Option<u32>,
        span: Span,
    ) -> Result<()> {
        let expected_ty = self.callee_type(addrspace);
        if self.module.types.is_valid(callee.ty)
            && matches!(self.module.types.get(callee.ty), Type::Pointer(_))
            && callee.ty != expected_ty
        {
            return Err(self.constant_type_mismatch(callee.ty, expected_ty, span));
        }
        Ok(())
    }

    /// Reads a callee. `Err` in the result is a local name, of which C++ LLVM
    /// makes a value after it has read the arguments.
    fn parse_callee(
        &mut self,
        addrspace: Option<u32>,
    ) -> Result<core::result::Result<Operand, LocalName<'a>>> {
        if self.is_label_start() {
            return Err(self.error("expected value token"));
        }
        if matches!(self.peek_kind(), TokenKind::Local(_)) {
            return self.expect_local().map(Err);
        }
        self.parse_constant_callee(addrspace).map(Ok)
    }

    /// The local value `name` as a callee.
    fn local_callee(
        &mut self,
        function: &mut Function,
        (name, numeric, span): LocalName<'a>,
        addrspace: Option<u32>,
    ) -> Result<Operand> {
        let ty = self.callee_type(addrspace);
        let local = match self.local_lookup(&name, numeric) {
            Some(local) => local,
            None => self
                .forward_value(function, name, numeric, ty, span)?
                .expect("a pointer is no block"),
        };
        if numeric {
            function.set_local_name_is_slot(local, true);
        }
        if function.local_type(local) == INVALID_TYPE {
            function.set_local_type(local, ty);
        }
        let operand = Operand::local(function.local_type(local), local);
        self.record_operand_use(operand)?;
        Ok(operand)
    }

    fn parse_constant_callee(&mut self, addrspace: Option<u32>) -> Result<Operand> {
        match self.peek_kind().clone() {
            TokenKind::Ident(text) if &*text == "asm" => {
                let constant = self.parse_inline_asm(INVALID_TYPE)?;
                let ty = self.module.types.pointer();
                Ok(Operand::constant(ty, constant))
            }
            TokenKind::Ident(text) if matches!(&*text, "undef" | "poison" | "null") => {
                self.advance();
                let ty = self.callee_type(addrspace);
                let constant = match &*text {
                    "undef" => self.module.const_undef(ty),
                    "poison" => self.module.const_poison(ty),
                    _ => self.module.const_null(ty),
                };
                Ok(Operand::constant(ty, constant))
            }
            TokenKind::Ident(text) if &*text == "getelementptr" => {
                let constant = self.parse_constant(INVALID_TYPE)?;
                let ty = self.module.constant(constant).ty;
                Ok(Operand::constant(ty, constant))
            }
            TokenKind::Ident(text) if &*text == "dso_local_equivalent" => {
                let span = self.peek().span;
                self.advance();
                let (ty, value) =
                    self.parse_global_value_operand("dso_local_equivalent", span, addrspace)?;
                let constant = self.module.add_constant(Constant::new(
                    ty,
                    ConstKind::Expr(ConstExpr::DsoLocalEquivalent { value }),
                ));
                Ok(Operand::constant(ty, constant))
            }
            TokenKind::Ident(text) if &*text == "no_cfi" => {
                let span = self.peek().span;
                self.advance();
                let (ty, value) = self.parse_global_value_operand("no_cfi", span, addrspace)?;
                let constant = self.module.add_constant(Constant::new(
                    ty,
                    ConstKind::Expr(ConstExpr::NoCfi { value }),
                ));
                Ok(Operand::constant(ty, constant))
            }
            TokenKind::Global(name) => {
                let span = self.peek().span;
                let quoted = self.peek().quoted;
                self.advance();
                let symbol = self.reference_symbol(&name, quoted, span)?;
                // The callee is a use of the function, which a uselistorder
                // directive counts as LLParser does.
                let operand = if let Some(id) = self.module.function_named(symbol)
                    && self.module.types.is_valid(self.module.functions[id].ty)
                {
                    Operand::function(self.module.functions[id].ty, id)
                } else if let Some(id) = self.module.global_named(symbol)
                    && self.module.types.is_valid(self.module.globals[id].ty)
                {
                    Operand::global(self.module.globals[id].ty, id)
                } else if let Some(id) = self.module.function_named(symbol) {
                    Operand::function(INVALID_TYPE, id)
                } else {
                    let id = self.module.function_or_insert(symbol);
                    self.implicit_functions.insert(id, symbol);
                    self.implicit_spans.entry(id).or_insert(span);
                    let name = self.module.name(symbol);
                    if name.starts_with("llvm.") && !crate::intrinsics::is_known_intrinsic(name) {
                        self.implicit_intrinsics.entry(symbol).or_insert(span);
                    }
                    Operand::function(INVALID_TYPE, id)
                };
                self.record_operand_use(operand)?;
                Ok(operand)
            }
            TokenKind::Float(text) if !is_double_bits(&text) => {
                Err(self.error("unexpected floating-point literal"))
            }
            _ => {
                let ty = self.callee_type(addrspace);
                let constant = self.parse_constant(ty)?;
                Ok(Operand::constant(ty, constant))
            }
        }
    }

    fn parse_global_value_operand(
        &mut self,
        what: &str,
        keyword_span: Span,
        expected_addrspace: Option<u32>,
    ) -> Result<(TypeId, Operand)> {
        if !matches!(self.peek_kind(), TokenKind::Global(_)) {
            self.require_global_name(&format!("expected global value name in {what}"))?;
        }
        let (name, span, quoted) = self.expect_global()?;
        let symbol = self.reference_symbol(&name, quoted, span)?;
        let ty = self.callee_type(expected_addrspace);
        if what == "dso_local_equivalent" {
            self.check_dso_local_equivalent(symbol, ty, keyword_span, span)?;
        } else {
            self.check_global_reference(symbol, ty, span)?;
        }
        // The value has this type: the checks above compared the two.
        let operand = if let Some(id) = self.module.function_named(symbol) {
            Operand::function(ty, id)
        } else if let Some(id) = self.module.global_named(symbol) {
            Operand::global(ty, id)
        } else {
            let id = self.module.function_or_insert(symbol);
            self.implicit_functions.insert(id, symbol);
            self.implicit_spans.entry(id).or_insert(span);
            Operand::function(ty, id)
        };
        self.record_operand_use(operand)?;
        Ok((ty, operand))
    }

    fn parse_inline_asm(&mut self, fn_ty: TypeId) -> Result<ConstId> {
        self.expect_ident_is("asm")?;
        self.parse_inline_asm_strings(fn_ty)
    }

    /// Reads inline assembly after its keyword.
    fn parse_inline_asm_strings(&mut self, fn_ty: TypeId) -> Result<ConstId> {
        let mut sideeffect = false;
        let mut alignstack = false;
        let mut inteldialect = false;
        let mut unwind = false;
        loop {
            match self.peek_kind() {
                TokenKind::Ident(text) if &**text == "sideeffect" => {
                    sideeffect = true;
                    self.advance();
                }
                TokenKind::Ident(text) if &**text == "alignstack" => {
                    alignstack = true;
                    self.advance();
                }
                TokenKind::Ident(text) if &**text == "inteldialect" => {
                    inteldialect = true;
                    self.advance();
                }
                TokenKind::Ident(text) if &**text == "unwind" => {
                    unwind = true;
                    self.advance();
                }
                _ => break,
            }
        }
        let asm = self.expect_string_bytes()?;
        if !self.eat_punct(',') {
            return Err(self.error("expected comma in inline asm expression"));
        }
        self.require_string("expected constraint string")?;
        let constraints = self.expect_string_bytes()?;
        let ty = self.module.types.pointer();
        Ok(self.module.add_constant(Constant::new(
            ty,
            ConstKind::InlineAsm(Box::new(InlineAsmData {
                fn_ty,
                asm,
                constraints,
                sideeffect,
                alignstack,
                inteldialect,
                unwind,
            })),
        )))
    }

    fn parse_instruction(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        let mnemonic = match self.peek_kind() {
            TokenKind::Ident(text) => text.clone(),
            _ => return Err(self.error("expected instruction opcode")),
        };
        if let Some(op) = BinOp::parse(&mnemonic) {
            self.advance();
            let mut flags = IntFlags::default();
            let mut fastmath = FastMath::default();
            if op.is_float() {
                fastmath = self.parse_fastmath()?;
            } else {
                while let TokenKind::Ident(text) = self.peek_kind() {
                    let text = text.clone();
                    match &*text {
                        "nsw" => flags.nsw = true,
                        "nuw" => flags.nuw = true,
                        "exact" => flags.exact = true,
                        "disjoint" => flags.disjoint = true,
                        _ => break,
                    }
                    self.advance();
                }
            }
            let span = self.peek().span;
            let ty = self.parse_type()?;
            let lhs = self.parse_value_forward(function, ty)?;
            let is_logical = matches!(op, BinOp::And | BinOp::Or | BinOp::Xor);
            self.expect_token(
                ',',
                if is_logical {
                    "expected ',' in logical operation"
                } else {
                    "expected ',' in arithmetic operation"
                },
            )?;
            let rhs = self.parse_value_forward(function, ty)?;
            let valid = match op.is_float() {
                true => self.is_float_or_vector(ty),
                false => self.is_int_or_vector(ty),
            };
            if !valid {
                let message = if is_logical {
                    "instruction requires integer or integer vector operands"
                } else {
                    "invalid operand type for instruction"
                };
                return Err(Error::parse_at(message, span));
            }
            return Ok((
                InstKind::Binary {
                    op,
                    flags,
                    fastmath,
                    lhs,
                    rhs,
                },
                Some(ty),
            ));
        }
        match &*mnemonic {
            "fneg" => {
                self.advance();
                let flags = self.parse_fastmath()?;
                let span = self.peek().span;
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                if !self.is_float_or_vector(ty) {
                    let message = "invalid operand type for instruction";
                    return Err(Error::parse_at(message, span));
                }
                Ok((InstKind::FNeg { flags, value }, Some(ty)))
            }
            "icmp" => {
                self.advance();
                let mut samesign = false;
                if self.eat_ident("samesign") {
                    samesign = true;
                }
                let pred = match self.peek_kind() {
                    TokenKind::Ident(text) => IcmpPred::parse(text),
                    _ => None,
                };
                let pred = pred.ok_or_else(|| self.error("expected icmp predicate (e.g. 'eq')"))?;
                self.advance();
                let span = self.peek().span;
                let ty = self.parse_type()?;
                let lhs = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after compare value")?;
                let rhs = self.parse_value_forward(function, ty)?;
                if !self.is_int_or_vector(ty) && !self.is_pointer_or_vector(ty) {
                    return Err(Error::parse_at("icmp requires integer operands", span));
                }
                let result_ty = self.comparison_result_type(ty);
                Ok((
                    InstKind::ICmp {
                        pred,
                        samesign,
                        lhs,
                        rhs,
                    },
                    Some(result_ty),
                ))
            }
            "fcmp" => {
                self.advance();
                let flags = self.parse_fastmath()?;
                let pred = match self.peek_kind() {
                    TokenKind::Ident(text) => FcmpPred::parse(text),
                    _ => None,
                };
                let pred =
                    pred.ok_or_else(|| self.error("expected fcmp predicate (e.g. 'oeq')"))?;
                self.advance();
                let span = self.peek().span;
                let ty = self.parse_type()?;
                let lhs = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after compare value")?;
                let rhs = self.parse_value_forward(function, ty)?;
                if !self.is_float_or_vector(ty) {
                    let message = "fcmp requires floating point operands";
                    return Err(Error::parse_at(message, span));
                }
                let result_ty = self.comparison_result_type(ty);
                Ok((
                    InstKind::FCmp {
                        pred,
                        flags,
                        lhs,
                        rhs,
                    },
                    Some(result_ty),
                ))
            }
            "alloca" => {
                self.advance();
                let mut inalloca = false;
                let mut swifterror = false;
                loop {
                    if self.eat_ident("inalloca") {
                        inalloca = true;
                    } else if self.eat_ident("swifterror") {
                        swifterror = true;
                    } else {
                        break;
                    }
                }
                // LLParser::parseAlloc: the element type first, its size only
                // when no alignment is given, both reported at the type.
                let ty_span = self.peek().span;
                let elem_ty = self.parse_type()?;
                if self.module.types.get(elem_ty).is_void() {
                    return Err(Error::parse_at(
                        "void type only allowed for function results",
                        ty_span,
                    ));
                }
                if matches!(
                    self.module.types.get(elem_ty),
                    Type::Label | Type::Metadata | Type::Token | Type::Function { .. }
                ) {
                    return Err(Error::parse_at("invalid type for alloca", ty_span));
                }
                let mut count: Option<Operand> = None;
                let mut count_span = ty_span;
                let mut align = None;
                // Not the data layout's: parseAlloc starts from zero.
                let mut addrspace = 0;
                let mut saw_addrspace = false;
                while self.eat_punct(',') {
                    if matches!(self.peek_kind(), TokenKind::Meta(_)) {
                        break;
                    }
                    // Only metadata may follow `addrspace(N),`. LLParser
                    // reports it at the next token, past a line break.
                    if saw_addrspace {
                        return Err(self.error("expected metadata after comma"));
                    }
                    if self.eat_ident("align") {
                        align = Some(self.parse_alignment()?);
                    } else if self.eat_ident("addrspace") {
                        addrspace = self.parse_addrspace()?;
                        saw_addrspace = true;
                    } else {
                        count_span = self.peek().span;
                        let count_ty = self.parse_type()?;
                        count = Some(self.parse_value_forward(function, count_ty)?);
                    }
                }
                if count
                    .is_some_and(|count| !matches!(self.module.types.get(count.ty), Type::Int(_)))
                {
                    return Err(Error::parse_at(
                        "element count must have integer type",
                        count_span,
                    ));
                }
                if align.is_none() {
                    if !self.module.is_sized_type(elem_ty) {
                        return Err(Error::parse_at("Cannot allocate unsized type", ty_span));
                    }
                    align = Some(self.alignment(elem_ty, true));
                }
                let ptr = self.module.types.pointer_in(addrspace);
                Ok((
                    InstKind::Alloca {
                        elem_ty,
                        count,
                        align: alignment(align),
                        inalloca,
                        swifterror,
                        addrspace,
                    },
                    Some(ptr),
                ))
            }
            "load" => {
                self.advance();
                let atomic = self.eat_ident("atomic");
                let volatile = self.eat_ident("volatile");
                let ty_span = self.peek().span;
                let ty = self.parse_type()?;
                if !self.eat_punct(',') {
                    return Err(self.error("expected comma after load's type"));
                }
                let ptr_span = self.peek().span;
                let ptr_ty = self.parse_type()?;
                let ptr = self.parse_value_forward(function, ptr_ty)?;
                let (syncscope, ordering) = if atomic {
                    let syncscope = self.parse_syncscope()?;
                    (syncscope, self.parse_atomic_ordering()?)
                } else {
                    (SyncScope::System, AtomicOrdering::NotAtomic)
                };
                let mut align = self.parse_optional_align()?;
                let is_pointer = matches!(self.module.types.get(ptr_ty), Type::Pointer(_));
                let message = if !is_pointer || !self.is_first_class_type(ty) {
                    "load operand must be a pointer to a first class type"
                } else if atomic && align.is_none() {
                    "atomic load must have explicit non-zero alignment"
                } else if atomic && !ordering.is_load_valid() {
                    "atomic load cannot use Release ordering"
                } else {
                    ""
                };
                if !message.is_empty() {
                    return Err(Error::parse_at(message, ptr_span));
                }
                if align.is_none() {
                    if !self.module.is_sized_type(ty) {
                        return Err(Error::parse_at(
                            "loading unsized types is not allowed",
                            ty_span,
                        ));
                    }
                    align = Some(self.alignment(ty, false));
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
            "store" => {
                self.advance();
                let atomic = self.eat_ident("atomic");
                let volatile = self.eat_ident("volatile");
                let value_span = self.peek().span;
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after store operand")?;
                let ptr_span = self.peek().span;
                let ptr_ty = self.parse_type()?;
                let ptr = self.parse_value_forward(function, ptr_ty)?;
                let (syncscope, ordering) = if atomic {
                    let syncscope = self.parse_syncscope()?;
                    (syncscope, self.parse_atomic_ordering()?)
                } else {
                    (SyncScope::System, AtomicOrdering::NotAtomic)
                };
                let mut align = self.parse_optional_align()?;
                if !matches!(self.module.types.get(ptr_ty), Type::Pointer(_)) {
                    let message = "store operand must be a pointer";
                    return Err(Error::parse_at(message, ptr_span));
                }
                let message = if !self.is_first_class_type(ty) {
                    "store operand must be a first class value"
                } else if atomic && align.is_none() {
                    "atomic store must have explicit non-zero alignment"
                } else if atomic && !ordering.is_store_valid() {
                    "atomic store cannot use Acquire ordering"
                } else {
                    ""
                };
                if !message.is_empty() {
                    return Err(Error::parse_at(message, value_span));
                }
                if align.is_none() {
                    if !self.module.is_sized_type(ty) {
                        return Err(Error::parse_at(
                            "storing unsized types is not allowed",
                            value_span,
                        ));
                    }
                    align = Some(self.alignment(ty, false));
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
            "atomicrmw" => {
                self.advance();
                let volatile = self.eat_ident("volatile");
                let elementwise = self.eat_ident("elementwise");
                let op = match self.peek_kind() {
                    TokenKind::Ident(text) => AtomicRmwOp::parse(text),
                    _ => None,
                };
                let op = op.ok_or_else(|| self.error("expected binary operation in atomicrmw"))?;
                self.advance();
                let ptr_span = self.peek().span;
                let ptr_ty = self.parse_type()?;
                let ptr = self.parse_value_forward(function, ptr_ty)?;
                self.expect_token(',', "expected ',' after atomicrmw address")?;
                let ty_span = self.peek().span;
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                let syncscope = self.parse_syncscope()?;
                let ordering = self.parse_atomic_ordering()?;
                let explicit_align = self.parse_optional_align()?;
                if !ordering.is_rmw_valid() {
                    return Err(self.error("atomicrmw cannot be unordered"));
                }
                if elementwise && ordering == AtomicOrdering::SequentiallyConsistent {
                    return Err(
                        self.error("atomicrmw elementwise cannot be sequentially consistent")
                    );
                }
                if !matches!(self.module.types.get(ptr_ty), Type::Pointer(_)) {
                    let message = "atomicrmw operand must be a pointer";
                    return Err(Error::parse_at(message, ptr_span));
                }
                if let Some(message) = self.atomicrmw_type_error(op, elementwise, ty) {
                    return Err(Error::parse_at(message, ty_span));
                }
                let inferred = explicit_align
                    .is_none()
                    .then(|| self.atomic_implicit_alignment(ty))
                    .flatten();
                let align = self.checked_atomic_alignment(explicit_align, inferred)?;
                Ok((
                    InstKind::AtomicRmw {
                        op,
                        elementwise,
                        ptr,
                        value,
                        align,
                        volatile,
                        ordering,
                        syncscope,
                    },
                    Some(ty),
                ))
            }
            "cmpxchg" => {
                self.advance();
                let weak = self.eat_ident("weak");
                let volatile = self.eat_ident("volatile");
                let ptr_span = self.peek().span;
                let ptr_ty = self.parse_type()?;
                let ptr = self.parse_value_forward(function, ptr_ty)?;
                self.expect_token(',', "expected ',' after cmpxchg address")?;
                let ty = self.parse_type()?;
                let cmp = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after cmpxchg cmp operand")?;
                let new_span = self.peek().span;
                let new_ty = self.parse_type()?;
                let new = self.parse_value_forward(function, new_ty)?;
                let syncscope = self.parse_syncscope()?;
                let success = self.parse_atomic_ordering()?;
                let failure = self.parse_atomic_ordering()?;
                let explicit_align = self.parse_optional_align()?;
                if !success.is_cmpxchg_success_valid() {
                    return Err(self.error("invalid cmpxchg success ordering"));
                }
                if !failure.is_cmpxchg_failure_valid() {
                    return Err(self.error("invalid cmpxchg failure ordering"));
                }
                if !matches!(self.module.types.get(ptr_ty), Type::Pointer(_)) {
                    let message = "cmpxchg operand must be a pointer";
                    return Err(Error::parse_at(message, ptr_span));
                }
                if new_ty != ty {
                    let message = "compare value and new value type do not match";
                    return Err(Error::parse_at(message, new_span));
                }
                if !self.is_first_class_type(ty) {
                    let message = "cmpxchg operand must be a first class value";
                    return Err(Error::parse_at(message, new_span));
                }
                let inferred = explicit_align
                    .is_none()
                    .then(|| self.atomic_implicit_alignment(ty))
                    .flatten();
                let align = self.checked_atomic_alignment(explicit_align, inferred)?;
                let i1 = self.module.types.int(1);
                let result_ty = self.module.types.intern(Type::Struct {
                    name: None,
                    fields: vec![ty, i1],
                    packed: false,
                });
                Ok((
                    InstKind::CmpXchg {
                        data: Box::new(CmpXchgData {
                            ptr,
                            cmp,
                            new,
                            align,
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
            "getelementptr" => {
                self.advance();
                let flags = self.parse_gep_flags();
                let source_ty = self.parse_type()?;
                if !self.eat_punct(',') {
                    return Err(self.error("expected comma after getelementptr's type"));
                }
                let ptr_span = self.peek().span;
                let ptr_ty = self.parse_type()?;
                let ptr = self.parse_value_forward(function, ptr_ty)?;
                if !self.is_pointer_or_vector(ptr_ty) {
                    let message = "base of getelementptr must be a pointer";
                    return Err(Error::parse_at(message, ptr_span));
                }
                let base_width = self.vector_width(ptr_ty);
                let mut width = base_width;
                let mut indices = Vec::new();
                while self.eat_punct(',') {
                    let span = self.peek().span;
                    let idx_ty = self.parse_type()?;
                    let value = self.parse_value_forward(function, idx_ty)?;
                    width = self.check_gep_index(idx_ty, width, span)?;
                    indices.push(GepIndex { ty: idx_ty, value });
                }
                if !indices.is_empty() {
                    self.check_gep_base(source_ty, ptr_span)?;
                    self.check_gep_indices(source_ty, ptr_ty, &indices, ptr_span)?;
                }
                let result_ty = match width {
                    Some((len, scalable)) if base_width.is_none() => {
                        self.module.types.vector(ptr_ty, len, scalable)
                    }
                    _ => ptr_ty,
                };
                Ok((
                    InstKind::Gep {
                        flags: flags as u8,
                        source_ty,
                        ptr,
                        indices: indices.into(),
                    },
                    Some(result_ty),
                ))
            }
            "call" => self.parse_call(function, TailKind::None),
            "callbr" => self.parse_callbr(function),
            "invoke" => self.parse_invoke(function),
            "landingpad" => self.parse_landingpad(function),
            "resume" => {
                self.advance();
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                Ok((InstKind::Resume { value }, None))
            }
            "catchswitch" => self.parse_catchswitch(function),
            "catchpad" => self.parse_catchpad(function),
            "cleanuppad" => self.parse_cleanuppad(function),
            "catchret" => self.parse_catchret(function),
            "cleanupret" => self.parse_cleanupret(function),
            "tail" | "musttail" | "notail" => {
                let tail = match &*mnemonic {
                    "tail" => TailKind::Tail,
                    "musttail" => TailKind::MustTail,
                    _ => TailKind::NoTail,
                };
                self.advance();
                self.parse_call(function, tail)
            }
            "phi" => {
                self.advance();
                let fastmath = self.parse_fastmath()?;
                let span = self.peek().span;
                let ty = self.parse_type()?;
                if !self.is_first_class_type(ty) {
                    let message = "phi node must have first class type";
                    return Err(Error::parse_at(message, span));
                }
                let mut incoming = Vec::new();
                if self.at_punct('[') {
                    loop {
                        self.expect_token('[', "expected '[' in phi value list")?;
                        let value = self.parse_value_forward(function, ty)?;
                        self.expect_token(',', "expected ',' after insertelement value")?;
                        let block = self.parse_block_value(function)?;
                        self.expect_token(']', "expected ']' in phi value list")?;
                        incoming.push((value, block));
                        if !self.eat_punct(',') {
                            break;
                        }
                    }
                }
                Ok((InstKind::Phi { incoming, fastmath }, Some(ty)))
            }
            "select" => {
                self.advance();
                let fastmath = self.parse_fastmath()?;
                let span = self.peek().span;
                let cond_ty = self.parse_type()?;
                let cond = self.parse_value_forward(function, cond_ty)?;
                self.expect_token(',', "expected ',' after select condition")?;
                let ty = self.parse_type()?;
                let on_true = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after select value")?;
                let ty2 = self.parse_type()?;
                let on_false = self.parse_value_forward(function, ty2)?;
                if let Some(message) = self.select_type_error(cond_ty, ty, ty2) {
                    return Err(Error::parse_at(message, span));
                }
                Ok((
                    InstKind::Select {
                        cond,
                        on_true,
                        on_false,
                        fastmath,
                    },
                    Some(ty),
                ))
            }
            "ret" => {
                self.advance();
                let span = self.peek().span;
                let ty = self.parse_type_or_void()?;
                let is_void = matches!(self.module.types.get(ty), Type::Void);
                let value = if is_void {
                    None
                } else {
                    Some(self.parse_value_forward(function, ty)?)
                };
                let result = match self.module.types.get(function.ty) {
                    Type::Function { ret, .. } => *ret,
                    _ => ty,
                };
                if ty != result {
                    let expected = llparser_type_string(&self.module.types, result);
                    return Err(Error::parse_at(
                        format!("value doesn't match function result type '{expected}'"),
                        span,
                    ));
                }
                Ok((InstKind::Ret { value }, None))
            }
            "br" => {
                self.advance();
                if self.at_ident("label") {
                    let dest = self.parse_block_ref(function)?;
                    Ok((InstKind::Br { dest }, None))
                } else {
                    let span = self.peek().span;
                    let ty = self.parse_type()?;
                    if matches!(self.module.types.get(ty), Type::Label) {
                        let dest = self.parse_block_value(function)?;
                        return Ok((InstKind::Br { dest }, None));
                    }
                    let cond = self.parse_value_forward(function, ty)?;
                    if !matches!(self.module.types.get(ty), Type::Int(1)) {
                        return Err(Error::parse_at(
                            "branch condition must have 'i1' type",
                            span,
                        ));
                    }
                    self.expect_token(',', "expected ',' after branch condition")?;
                    let then_block = self.parse_block_ref(function)?;
                    self.expect_token(',', "expected ',' after true destination")?;
                    let else_block = self.parse_block_ref(function)?;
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
            "switch" => {
                self.advance();
                let condition_loc = self.peek().span;
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                self.expect_token(',', "expected ',' after switch condition")?;
                let default = self.parse_block_ref(function)?;
                self.expect_token('[', "expected '[' with switch table")?;
                if !matches!(self.module.types.get(ty), Type::Int(_)) {
                    return Err(Error::parse_at(
                        "switch condition must have integer type",
                        condition_loc,
                    ));
                }
                let mut cases = Vec::new();
                let mut seen = FastHashSet::default();
                if !self.eat_punct(']') {
                    loop {
                        let case_loc = self.peek().span;
                        let case_ty = self.parse_type()?;
                        let case_value = if matches!(self.peek_kind(), TokenKind::Local(_)) {
                            self.parse_value_forward(function, case_ty)?;
                            None
                        } else {
                            Some(self.parse_constant(case_ty)?)
                        };
                        self.expect_token(',', "expected ',' after case value")?;
                        let block = self.parse_block_ref(function)?;
                        let key = case_value.and_then(|value| {
                            Some((value, crate::verify::switch_case_key(&self.module, value)?))
                        });
                        let Some((case_value, key)) = key else {
                            return Err(Error::parse_at(
                                "case value is not a constant integer",
                                case_loc,
                            ));
                        };
                        if !seen.insert((case_ty, key)) {
                            return Err(Error::parse_at(
                                "duplicate case value in switch",
                                case_loc,
                            ));
                        }
                        cases.push((case_value, block));
                        if self.at_punct(']') {
                            break;
                        }
                    }
                    self.expect_punct(']')?;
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
            "extractvalue" => {
                self.advance();
                let aggregate_loc = self.peek().span;
                let aggregate_ty = self.parse_type()?;
                let aggregate = self.parse_value_forward(function, aggregate_ty)?;
                let aggregate_ty =
                    self.require_operand_type(aggregate, aggregate_ty, "extractvalue aggregate")?;
                let indices = self.parse_aggregate_indices()?;
                if !self.is_aggregate_type(aggregate_ty) {
                    return Err(Error::parse_at(
                        "extractvalue operand must be aggregate type",
                        aggregate_loc,
                    ));
                }
                let result_ty = self
                    .module
                    .types
                    .aggregate_indexed(aggregate_ty, &indices)
                    .ok_or_else(|| {
                        Error::parse_at("invalid indices for extractvalue", aggregate_loc)
                    })?;
                Ok((
                    InstKind::ExtractValue {
                        aggregate,
                        indices: indices.into(),
                    },
                    Some(result_ty),
                ))
            }
            "insertvalue" => {
                self.advance();
                let aggregate_loc = self.peek().span;
                let aggregate_ty = self.parse_type()?;
                let aggregate = self.parse_value_forward(function, aggregate_ty)?;
                let aggregate_ty =
                    self.require_operand_type(aggregate, aggregate_ty, "insertvalue aggregate")?;
                self.expect_token(',', "expected comma after insertvalue operand")?;
                let value_loc = self.peek().span;
                let value_ty = self.parse_type()?;
                let value = self.parse_value_forward(function, value_ty)?;
                let value_ty = self.require_operand_type(value, value_ty, "insertvalue value")?;
                let indices = self.parse_aggregate_indices()?;
                if !self.is_aggregate_type(aggregate_ty) {
                    return Err(Error::parse_at(
                        "insertvalue operand must be aggregate type",
                        aggregate_loc,
                    ));
                }
                let expected = self
                    .module
                    .types
                    .aggregate_indexed(aggregate_ty, &indices)
                    .ok_or_else(|| {
                        Error::parse_at("invalid indices for insertvalue", aggregate_loc)
                    })?;
                if expected != value_ty {
                    return Err(Error::parse_at(
                        format!(
                            "insertvalue operand and field disagree in type: '{}' instead of '{}'",
                            llparser_type_string(&self.module.types, value_ty),
                            llparser_type_string(&self.module.types, expected)
                        ),
                        value_loc,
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
                    Some(aggregate_ty),
                ))
            }
            "extractelement" => {
                self.advance();
                let span = self.peek().span;
                let vector_ty = self.parse_type()?;
                let vector = self.parse_value_forward(function, vector_ty)?;
                self.expect_token(',', "expected ',' after extract value")?;
                let index_ty = self.parse_type()?;
                let index = self.parse_value_forward(function, index_ty)?;
                let result_ty = self.module.types.vector_element(vector_ty);
                let is_index = matches!(self.module.types.get(index_ty), Type::Int(_));
                let Some(result_ty) = result_ty.filter(|_| is_index) else {
                    return Err(Error::parse_at("invalid extractelement operands", span));
                };
                Ok((InstKind::ExtractElement { vector, index }, Some(result_ty)))
            }
            "insertelement" => {
                self.advance();
                let span = self.peek().span;
                let vector_ty = self.parse_type()?;
                let vector = self.parse_value_forward(function, vector_ty)?;
                self.expect_token(',', "expected ',' after insertelement value")?;
                let value_ty = self.parse_type()?;
                let value = self.parse_value_forward(function, value_ty)?;
                self.expect_token(',', "expected ',' after insertelement value")?;
                let index_ty = self.parse_type()?;
                let index = self.parse_value_forward(function, index_ty)?;
                if self.module.types.vector_element(vector_ty) != Some(value_ty)
                    || !matches!(self.module.types.get(index_ty), Type::Int(_))
                {
                    return Err(Error::parse_at("invalid insertelement operands", span));
                }
                Ok((
                    InstKind::InsertElement {
                        vector,
                        value,
                        index,
                    },
                    Some(vector_ty),
                ))
            }
            "shufflevector" => {
                self.advance();
                let span = self.peek().span;
                let first_ty = self.parse_type()?;
                let first = self.parse_value_forward(function, first_ty)?;
                self.expect_token(',', "expected ',' after shuffle mask")?;
                let second_ty = self.parse_type()?;
                let second = self.parse_value_forward(function, second_ty)?;
                self.expect_token(',', "expected ',' after shuffle value")?;
                let mask_ty = self.parse_type()?;
                let mask = self.parse_value_forward(function, mask_ty)?;
                let mask = self.canonicalize_shuffle_mask(mask);
                let result_ty = self.shuffle_type(first_ty, second_ty, mask);
                let Some(result_ty) = result_ty else {
                    return Err(Error::parse_at("invalid shufflevector operands", span));
                };
                Ok((
                    InstKind::ShuffleVector {
                        first,
                        second,
                        mask,
                    },
                    Some(result_ty),
                ))
            }
            "freeze" => {
                self.advance();
                let ty = self.parse_type()?;
                let value = self.parse_value_forward(function, ty)?;
                let ty = self.require_operand_type(value, ty, "freeze value")?;
                Ok((InstKind::Freeze { value }, Some(ty)))
            }
            "fence" => {
                self.advance();
                let syncscope = self.parse_syncscope()?;
                let ordering = self.parse_atomic_ordering()?;
                if !ordering.is_fence_valid() {
                    return Err(self.error(if ordering == AtomicOrdering::Unordered {
                        "fence cannot be unordered"
                    } else {
                        "fence cannot be monotonic"
                    }));
                }
                Ok((
                    InstKind::Fence {
                        ordering,
                        syncscope,
                    },
                    None,
                ))
            }
            "va_arg" => {
                self.advance();
                let list_ty = self.parse_type()?;
                let list = self.parse_value_forward(function, list_ty)?;
                self.expect_token(',', "expected ',' after vaarg operand")?;
                let span = self.peek().span;
                let ty = self.parse_type()?;
                if !self.is_first_class_type(ty) {
                    let message = "va_arg requires operand with first class type";
                    return Err(Error::parse_at(message, span));
                }
                Ok((InstKind::VaArg { list, ty }, Some(ty)))
            }
            "indirectbr" => {
                self.advance();
                let span = self.peek().span;
                let address_ty = self.parse_type()?;
                let address = self.parse_value_forward(function, address_ty)?;
                self.expect_token(',', "expected ',' after indirectbr address")?;
                self.expect_token('[', "expected '[' with indirectbr")?;
                if !matches!(self.module.types.get(address_ty), Type::Pointer(_)) {
                    let message = "indirectbr address must have pointer type";
                    return Err(Error::parse_at(message, span));
                }
                let mut destinations = Vec::new();
                if !self.eat_punct(']') {
                    loop {
                        destinations.push(self.parse_block_ref(function)?);
                        if !self.eat_punct(',') {
                            break;
                        }
                    }
                    self.expect_token(']', "expected ']' at end of block list")?;
                }
                Ok((
                    InstKind::IndirectBr {
                        address,
                        destinations: destinations.into_boxed_slice(),
                    },
                    None,
                ))
            }
            "unreachable" => {
                self.advance();
                Ok((InstKind::Unreachable, None))
            }
            other => {
                if let Some(op) = CastOp::parse(other) {
                    self.advance();
                    let flags = if op == CastOp::Trunc {
                        let mut flags = 0;
                        loop {
                            if self.eat_ident("nuw") {
                                flags |= 1;
                            } else if self.eat_ident("nsw") {
                                flags |= 2;
                            } else {
                                break;
                            }
                        }
                        flags
                    } else if op == CastOp::ZExt {
                        u32::from(self.eat_ident("nneg"))
                    } else if op == CastOp::UIToFP {
                        let fastmath = self.parse_fastmath()?;
                        let nneg = u32::from(self.eat_ident("nneg"));
                        ((fastmath.to_bits() as u32) << 1) | nneg
                    } else if op.is_fp_cast() {
                        self.parse_fastmath()?.to_bits() as u32
                    } else {
                        0
                    };
                    // parseCast reports an invalid cast at the operand.
                    let loc = self.peek().span;
                    let ty = self.parse_type()?;
                    let value = self.parse_value_forward(function, ty)?;
                    self.expect_word("to", "expected 'to' after cast value")?;
                    let to = self.parse_type()?;
                    self.check_cast(op, ty, to, loc)?;
                    Ok((
                        InstKind::Cast {
                            op,
                            value,
                            to,
                            flags,
                        },
                        Some(to),
                    ))
                } else {
                    Err(self.error("expected instruction opcode"))
                }
            }
        }
    }

    /// What `LLParser::parseAtomicRMW` says about the type of the value.
    fn atomicrmw_type_error(
        &self,
        op: AtomicRmwOp,
        elementwise: bool,
        ty: TypeId,
    ) -> Option<String> {
        if let Some((_, true)) = self.vector_width(ty) {
            return Some("atomicrmw operand may not be scalable".into());
        }
        if elementwise && !matches!(self.module.types.get(ty), Type::Vector { .. }) {
            return Some("atomicrmw elementwise operand must be a fixed vector type".into());
        }
        let (valid, wanted) = if op == AtomicRmwOp::Xchg {
            (
                self.is_int_or_vector(ty)
                    || self.is_float_or_vector(ty)
                    || self.is_pointer_or_vector(ty),
                "an integer type, a floating-point type, a pointer type, or a fixed vector of \
                 any of these types",
            )
        } else if op.is_float() {
            (
                self.is_float_or_vector(ty),
                "a floating point or fixed vector of floating point type",
            )
        } else {
            (
                self.is_int_or_vector(ty),
                "an integer or fixed vector of integer type",
            )
        };
        if !valid {
            return Some(format!(
                "atomicrmw {} operand must be {wanted}",
                op.as_str()
            ));
        }
        let bytes = self.module.type_bit_width(ty)?.div_ceil(8);
        (!bytes.is_power_of_two())
            .then(|| "atomicrmw operand must have a power-of-two byte size".into())
    }

    /// `SelectInst::areInvalidOperands`.
    fn select_type_error(
        &self,
        condition: TypeId,
        ty: TypeId,
        other: TypeId,
    ) -> Option<&'static str> {
        let types = &self.module.types;
        if ty != other {
            return Some("both values to select must have same type");
        }
        if matches!(types.get(ty), Type::Token) {
            return Some("select values cannot have token type");
        }
        let Type::Vector { elem, .. } = types.get(condition) else {
            return (!matches!(types.get(condition), Type::Int(1)))
                .then_some("select condition must be i1 or <n x i1>");
        };
        if !matches!(types.get(*elem), Type::Int(1)) {
            return Some("vector select condition element type must be i1");
        }
        if !matches!(types.get(ty), Type::Vector { .. }) {
            return Some("selected values for vector select must be vectors");
        }
        (self.vector_width(ty) != self.vector_width(condition)).then_some(
            "vector select requires selected vectors to have the same vector length as select \
             condition",
        )
    }

    /// The type of a `shufflevector`, or `None` when
    /// `ShuffleVectorInst::isValidOperands` rejects the operands.
    fn shuffle_type(&mut self, first: TypeId, second: TypeId, mask: Operand) -> Option<TypeId> {
        let types = &self.module.types;
        let (elem, len, scalable) = types.vector_info(first)?;
        let (mask_elem, mask_len, mask_scalable) = types.vector_info(mask.ty)?;
        if second != first
            || mask_scalable != scalable
            || !matches!(types.get(mask_elem), Type::Int(32))
        {
            return None;
        }
        let OperandKind::Const(id) = mask.kind() else {
            return None;
        };
        let limit = u128::from(len) * 2;
        let is_element = |id: ConstId| match self.module.constant(id).kind {
            ConstKind::Undef | ConstKind::Poison | ConstKind::ZeroInitializer => true,
            ConstKind::Int(value) => value < limit,
            _ => false,
        };
        let valid = match &self.module.constant(id).kind {
            ConstKind::Undef | ConstKind::Poison | ConstKind::ZeroInitializer => true,
            _ if scalable => false,
            ConstKind::Aggregate(elements) => elements.iter().all(|&element| is_element(element)),
            _ => false,
        };
        valid.then(|| self.module.types.vector(elem, mask_len, mask_scalable))
    }

    fn canonicalize_shuffle_mask(&mut self, mask: Operand) -> Operand {
        let OperandKind::Const(id) = mask.kind() else {
            return mask;
        };
        let ty = mask.ty;
        let kind = &self.module.constant(id).kind;
        match kind {
            ConstKind::Undef => Operand::constant(ty, self.module.const_poison(ty)),
            ConstKind::Aggregate(elems) => {
                if !elems
                    .iter()
                    .any(|&elem| matches!(self.module.constant(elem).kind, ConstKind::Undef))
                {
                    return mask;
                }
                let elems = elems.clone();
                let mut canonical = Vec::with_capacity(elems.len());
                for elem in elems {
                    let elem_ty = self.module.constant(elem).ty;
                    if matches!(self.module.constant(elem).kind, ConstKind::Undef) {
                        canonical.push(self.module.const_poison(elem_ty));
                    } else {
                        canonical.push(elem);
                    }
                }
                Operand::constant(ty, self.module.const_aggregate(ty, canonical))
            }
            _ => mask,
        }
    }

    fn comparison_result_type(&mut self, ty: TypeId) -> TypeId {
        let vector = match self.module.types.get(ty) {
            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
            _ => None,
        };
        let i1 = self.module.types.int(1);
        match vector {
            Some((len, scalable)) => self.module.types.vector(i1, len, scalable),
            None => i1,
        }
    }

    fn parse_syncscope(&mut self) -> Result<SyncScope> {
        if !self.eat_ident("syncscope") {
            return Ok(SyncScope::System);
        }
        self.expect_token('(', "Expected '(' in syncscope")?;
        if !matches!(self.peek_kind(), TokenKind::Str(_)) || self.is_label_start() {
            return Err(self.error("Expected synchronization scope name"));
        }
        let name = self.expect_name_string()?;
        self.expect_token(')', "Expected ')' in syncscope")?;
        match name.as_str() {
            "" => Ok(SyncScope::System),
            "singlethread" => Ok(SyncScope::SingleThread),
            _ => self
                .module
                .intern_sync_scope(&name)
                .map(SyncScope::Custom)
                .ok_or_else(|| self.error("too many custom synchronization scopes")),
        }
    }

    fn parse_atomic_ordering(&mut self) -> Result<AtomicOrdering> {
        let ordering = match self.peek_kind() {
            TokenKind::Ident(text) => AtomicOrdering::parse(text),
            _ => None,
        };
        let ordering =
            ordering.ok_or_else(|| self.error("Expected ordering on atomic instruction"))?;
        self.advance();
        Ok(ordering)
    }

    fn resolved_operand_type(&mut self, operand: Operand) -> TypeId {
        match operand.kind() {
            OperandKind::Global(_) | OperandKind::Function(_) => self.module.types.pointer(),
            _ => operand.ty,
        }
    }

    fn require_operand_type(
        &mut self,
        operand: Operand,
        written: TypeId,
        what: &str,
    ) -> Result<TypeId> {
        let actual = self.resolved_operand_type(operand);
        if actual != written {
            return Err(self.error(format!("{what} type does not match the operand")));
        }
        Ok(actual)
    }

    /// `LLParser::parseIndexList`.
    fn parse_aggregate_indices(&mut self) -> Result<Vec<u32>> {
        let mut indices = Vec::new();
        if !self.at_punct(',') {
            return Err(self.error("expected ',' as start of index list"));
        }
        // `eat_punct` leaves the comma before a metadata attachment.
        while self.eat_punct(',') {
            let Some((value, _)) = self.debug_integer().filter(|(_, negative)| !negative) else {
                return Err(self.error("expected integer"));
            };
            let index = value
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| self.error("expected 32-bit integer (too large)"))?;
            self.advance();
            indices.push(index);
        }
        // `!name` is one token to LLLexer, and `!0` is a `!`.
        if self.at_punct(',')
            && matches!(self.peek_kind_at(1), TokenKind::Meta(_))
            && self.tokens.get(1).numeric
        {
            self.advance();
            return Err(self.error("expected integer"));
        }
        if indices.is_empty() {
            self.advance();
            return Err(self.error("expected index"));
        }
        Ok(indices)
    }

    fn parse_call(
        &mut self,
        function: &mut Function,
        tail: TailKind,
    ) -> Result<(InstKind, Option<TypeId>)> {
        let call = self.parse_call_common(function, "call", tail)?;
        if tail == TailKind::MustTail {
            let function_varargs = matches!(
                self.module.types.get(function.ty),
                Type::Function { varargs: true, .. }
            );
            if function_varargs && !call.varargs {
                return Err(self.error(
                    "expected '...' at end of argument list for musttail call in varargs function",
                ));
            }
            if !function_varargs && call.varargs {
                return Err(self.error(
                    "unexpected ellipsis in argument list for musttail call in non-varargs function",
                ));
            }
        }
        let result_ty = if self.module.types.get(call.ret_ty).is_void() {
            None
        } else {
            Some(call.ret_ty)
        };
        Ok((
            InstKind::Call {
                tail,
                data: Box::new(CallData {
                    ret_ty: call.ret_ty,
                    fn_ty: call.fn_ty,
                    callee: call.callee,
                    args: call.args,
                    arg_attrs: call.arg_attrs,
                    fastmath: call.fastmath,
                    calling_conv: call.calling_conv,
                    operand_bundles: call.operand_bundles,
                    ret_attrs: into_attributes(call.ret_attrs),
                    attrs: into_attributes(call.attrs),
                    attr_group: None,
                }),
            },
            result_ty,
        ))
    }

    fn parse_callbr(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        let call = self.parse_call_common(function, "callbr", TailKind::None)?;
        self.expect_word("to", "expected 'to' in callbr")?;
        let default_dest = self.parse_block_ref(function)?;
        self.expect_token('[', "expected '[' in callbr")?;
        let mut indirect_dests = Vec::new();
        if !self.eat_punct(']') {
            loop {
                indirect_dests.push(self.parse_block_ref(function)?);
                if !self.eat_punct(',') {
                    break;
                }
            }
            self.expect_token(']', "expected ']' at end of block list")?;
        }
        if let Some(error) = call.arg_error {
            return Err(error);
        }
        let result_ty = if self.module.types.get(call.ret_ty).is_void() {
            None
        } else {
            Some(call.ret_ty)
        };
        Ok((
            InstKind::CallBr {
                data: Box::new(CallData {
                    ret_ty: call.ret_ty,
                    fn_ty: call.fn_ty,
                    callee: call.callee,
                    args: call.args,
                    arg_attrs: call.arg_attrs,
                    fastmath: call.fastmath,
                    calling_conv: call.calling_conv,
                    operand_bundles: call.operand_bundles,
                    ret_attrs: into_attributes(call.ret_attrs),
                    attrs: into_attributes(call.attrs),
                    attr_group: None,
                }),
                default_dest,
                indirect_dests: indirect_dests.into_boxed_slice(),
            },
            result_ty,
        ))
    }

    fn parse_invoke(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        let call = self.parse_call_common(function, "invoke", TailKind::None)?;
        self.expect_word("to", "expected 'to' in invoke")?;
        let normal_dest = self.parse_block_ref(function)?;
        self.expect_word("unwind", "expected 'unwind' in invoke")?;
        let unwind_dest = self.parse_block_ref(function)?;
        if let Some(error) = call.arg_error {
            return Err(error);
        }
        let result_ty = if self.module.types.get(call.ret_ty).is_void() {
            None
        } else {
            Some(call.ret_ty)
        };
        Ok((
            InstKind::Invoke {
                data: Box::new(CallData {
                    ret_ty: call.ret_ty,
                    fn_ty: call.fn_ty,
                    callee: call.callee,
                    args: call.args,
                    arg_attrs: call.arg_attrs,
                    fastmath: call.fastmath,
                    calling_conv: call.calling_conv,
                    operand_bundles: call.operand_bundles,
                    ret_attrs: into_attributes(call.ret_attrs),
                    attrs: into_attributes(call.attrs),
                    attr_group: None,
                }),
                normal_dest,
                unwind_dest,
            },
            result_ty,
        ))
    }

    fn parse_landingpad(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        let ty = self.parse_type()?;
        let cleanup = !self.is_label_start() && self.eat_ident("cleanup");
        let mut clauses = Vec::new();
        loop {
            let clause = if self.is_label_start() {
                break;
            } else if self.eat_ident("catch") {
                LandingPadClause::Catch
            } else if self.eat_ident("filter") {
                LandingPadClause::Filter
            } else {
                break;
            };
            let span = self.peek().span;
            let clause_ty = self.parse_type()?;
            let value = self.parse_value_forward(function, clause_ty)?;
            let is_array = matches!(self.module.types.get(clause_ty), Type::Array { .. });
            let message = match clause {
                LandingPadClause::Catch if is_array => "'catch' clause has an invalid type",
                LandingPadClause::Filter if !is_array => "'filter' clause has an invalid type",
                _ if matches!(value.kind(), OperandKind::Local(_))
                    || matches!(self.module.types.get(clause_ty), Type::Label) =>
                {
                    "clause argument must be a constant"
                }
                _ => "",
            };
            if !message.is_empty() {
                return Err(Error::parse_at(message, span));
            }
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

    /// The scope of the instruction `name`.
    fn parse_parent_pad(&mut self, function: &mut Function, name: &str) -> Result<Option<Operand>> {
        if !self.at_ident("within") {
            return Err(self.error(format!("expected 'within' after {name}")));
        }
        self.advance();
        let is_none = self.at_ident("none") && !self.is_label_start();
        if is_none && name != "catchpad" {
            self.advance();
            return Ok(None);
        }
        if !matches!(self.peek_kind(), TokenKind::Local(_)) {
            return Err(self.error(format!("expected scope value for {name}")));
        }
        let ty = self.module.types.intern(Type::Token);
        Ok(Some(self.parse_value_forward(function, ty)?))
    }

    /// `to caller` or a block, after `unwind` in the instruction `name`.
    fn parse_unwind_dest(
        &mut self,
        function: &mut Function,
        name: &str,
    ) -> Result<Option<BlockId>> {
        if self.eat_ident("to") {
            if !self.at_ident("caller") {
                return Err(self.error(format!("expected 'caller' in {name}")));
            }
            self.advance();
            return Ok(None);
        }
        Ok(Some(self.parse_block_ref(function)?))
    }

    fn parse_catchswitch(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        let parent_pad = self.parse_parent_pad(function, "catchswitch")?;
        self.expect_token('[', "expected '[' with catchswitch labels")?;
        let mut handlers = Vec::new();
        loop {
            handlers.push(self.parse_block_ref(function)?);
            if !self.eat_punct(',') {
                break;
            }
        }
        self.expect_token(']', "expected ']' after catchswitch labels")?;
        self.expect_word("unwind", "expected 'unwind' after catchswitch scope")?;
        let unwind_dest = self.parse_unwind_dest(function, "catchswitch")?;
        let ty = self.module.types.intern(Type::Token);
        Ok((
            InstKind::CatchSwitch {
                data: Box::new(crate::inst::CatchSwitchData {
                    parent_pad,
                    handlers,
                    unwind_dest,
                }),
            },
            Some(ty),
        ))
    }

    fn parse_pad_args(&mut self, function: &mut Function) -> Result<Vec<Operand>> {
        self.expect_token('[', "expected '[' in catchpad/cleanuppad")?;
        let mut args = Vec::new();
        while !self.eat_punct(']') {
            if !args.is_empty() {
                self.expect_token(',', "expected ',' in argument list")?;
            }
            let ty = self.parse_type()?;
            args.push(if matches!(self.module.types.get(ty), Type::Metadata) {
                let id = self.parse_metadata(Some(function))?;
                Operand::metadata(ty, id)
            } else {
                self.parse_value_forward(function, ty)?
            });
        }
        Ok(args)
    }

    fn parse_catchpad(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        let parent_pad = self.parse_parent_pad(function, "catchpad")?;
        let args = self.parse_pad_args(function)?;
        let ty = self.module.types.intern(Type::Token);
        Ok((
            InstKind::CatchPad {
                parent_pad,
                args: args.into_boxed_slice(),
            },
            Some(ty),
        ))
    }

    fn parse_cleanuppad(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        let parent_pad = self.parse_parent_pad(function, "cleanuppad")?;
        let args = self.parse_pad_args(function)?;
        let ty = self.module.types.intern(Type::Token);
        Ok((
            InstKind::CleanupPad {
                parent_pad,
                args: args.into_boxed_slice(),
            },
            Some(ty),
        ))
    }

    fn parse_catchret(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        self.expect_word("from", "expected 'from' after catchret")?;
        let ty = self.module.types.intern(Type::Token);
        let catch_pad = self.parse_value_forward(function, ty)?;
        self.expect_word("to", "expected 'to' in catchret")?;
        let successor = self.parse_block_ref(function)?;
        Ok((
            InstKind::CatchRet {
                catch_pad,
                successor,
            },
            None,
        ))
    }

    fn parse_cleanupret(&mut self, function: &mut Function) -> Result<(InstKind, Option<TypeId>)> {
        self.advance();
        self.expect_word("from", "expected 'from' after cleanupret")?;
        let ty = self.module.types.intern(Type::Token);
        let cleanup_pad = self.parse_value_forward(function, ty)?;
        self.expect_word("unwind", "expected 'unwind' in cleanupret")?;
        let unwind_dest = self.parse_unwind_dest(function, "cleanupret")?;
        Ok((
            InstKind::CleanupRet {
                cleanup_pad,
                unwind_dest,
            },
            None,
        ))
    }

    fn parse_call_common(
        &mut self,
        function: &mut Function,
        mnemonic: &str,
        tail: TailKind,
    ) -> Result<ParsedCall> {
        // LLParser reports a missing argument at the token after the
        // instruction's first keyword: after `call`, `invoke` or `callbr`,
        // or at `call` itself after `tail`, `musttail` or `notail`.
        let mnemonic_span = self.peek().span;
        self.expect_ident_is(mnemonic)?;
        let call_span = if tail == TailKind::None {
            self.peek().span
        } else {
            mnemonic_span
        };
        let fastmath = self.parse_fastmath()?;
        let mut attrs = Vec::new();
        let mut calling_conv = 0;
        if let TokenKind::Ident(text) = self.peek_kind() {
            if &**text == "cc" {
                self.advance();
                calling_conv = self.expect_uint32()?;
            } else if &**text == "ccc" {
                self.advance();
                calling_conv = 0;
            } else if &**text == "riscv_vls_cc" {
                self.advance();
                let vlen = if self.eat_punct('(') {
                    let value = self.expect_uint32()?;
                    self.expect_punct(')')?;
                    value
                } else {
                    128
                };
                calling_conv = crate::riscv_vls_cc_from_vlen(vlen)
                    .ok_or_else(|| self.error("unknown RISC-V ABI VLEN"))?;
            } else if let Some(value) = crate::parse_calling_conv(text) {
                calling_conv = value;
                self.advance();
            }
        }
        let mut ret_attrs = Vec::new();
        let mut misplaced_ret_attr = None;
        let mut callee_addrspace = None;
        loop {
            if matches!(self.peek_kind(), TokenKind::Ident(text) if &**text == "addrspace") {
                let span = self.peek().span;
                if mnemonic == "callbr" {
                    return Err(Error::parse_at(
                        "callbr does not support an address space modifier",
                        span,
                    ));
                }
                self.advance();
                let addrspace = self.parse_addrspace()?;
                if callee_addrspace.replace(addrspace).is_some() {
                    return Err(Error::parse_at("duplicate call address space", span));
                }
                continue;
            }
            match self.peek_kind().clone() {
                TokenKind::Ident(text) if is_param_or_return_attr_keyword(&text) => {
                    ret_attrs.push(
                        self.parse_placed_attribute(AttrPlace::Return, &mut misplaced_ret_attr)?,
                    );
                }
                TokenKind::Str(_) => ret_attrs.push(self.parse_attribute_token()?),
                _ => break,
            }
        }
        if let Some(error) = misplaced_ret_attr {
            return Err(error);
        }
        crate::attrs::sort_attributes(&mut ret_attrs);
        let ret_span = self.peek().span;
        let ty = self.parse_type_or_void()?;
        let ret_ty = match self.module.types.get(ty) {
            Type::Function { ret, .. } => *ret,
            _ => ty,
        };
        let callee_span = self.peek().span;
        let callee = self.parse_callee(callee_addrspace)?;
        self.expect_token('(', "expected '(' in call")?;
        let mut args = Vec::new();
        let mut arg_attrs: Vec<Arc<Vec<Attribute>>> = Vec::new();
        let mut varargs = false;
        // LLParser checks the arguments against an explicit function type
        // once the whole call is parsed, after the callee (inline asm
        // constraints included); the first mismatch waits until then.
        let mut arg_error = None;
        if !self.at_punct(')') {
            loop {
                if self.eat_ellipsis() {
                    varargs = true;
                    break;
                }
                let arg_span = self.peek().span;
                let arg_ty = self.parse_type()?;
                self.check_argument_type(arg_ty, arg_span)?;
                if matches!(self.module.types.get(arg_ty), Type::Metadata) {
                    let id = self.parse_metadata(Some(function))?;
                    args.push(Operand::metadata(arg_ty, id));
                } else {
                    let attrs = self.parse_param_attrs()?;
                    if !attrs.is_empty() {
                        while arg_attrs.len() < args.len() {
                            arg_attrs.push(empty_attributes());
                        }
                        arg_attrs.push(into_attributes(attrs));
                    }
                    args.push(self.parse_value_forward(function, arg_ty)?);
                }
                if arg_error.is_none() {
                    arg_error = self.check_call_argument(ty, args.len() - 1, arg_ty, arg_span);
                }
                if !self.eat_punct(',') {
                    break;
                }
            }
        }
        if arg_error.is_none()
            && let Type::Function { params, .. } = self.module.types.get(ty)
            && args.len() < params.len()
        {
            arg_error = Some(Error::parse_at(
                "not enough parameters specified for call",
                call_span,
            ));
        }
        while arg_attrs.len() < args.len() {
            arg_attrs.push(empty_attributes());
        }
        // parseParameterList's messages: an argument not followed by `)`
        // wants a comma; the ellipsis must end the list.
        if !self.eat_punct(')') {
            return Err(self.error(if varargs {
                "expected ')' at end of argument list"
            } else {
                "expected ',' in argument list"
            }));
        }
        // A call reports a bad argument once it is parsed; an invoke or a
        // callbr hands it on, to report after its labels.
        let report_arg_error_now = mnemonic == "call";
        self.parse_call_attrs(&mut attrs)?;
        self.has_attr_list |= match attrs.as_slice() {
            [] => false,
            [attr] => !attr.0.starts_with('#'),
            _ => true,
        };
        crate::attrs::upgrade_memory_keywords(&mut attrs);
        crate::attrs::sort_attributes(&mut attrs);
        let operand_bundles = self.parse_operand_bundles(function)?;
        // The type and the callee are checked before the arguments, where
        // those are.
        let is_return_type = self.module.types.is_return_type(ret_ty);
        let checked = if is_return_type {
            callee
                .or_else(|name| self.local_callee(function, name, callee_addrspace))
                .and_then(|callee| {
                    self.check_callee_type(function, callee, callee_addrspace, callee_span)?;
                    Ok(callee)
                })
        } else {
            Err(Error::parse_at(
                "Invalid result type for LLVM function",
                ret_span,
            ))
        };
        let callee = match checked {
            Ok(callee) => callee,
            Err(error) if report_arg_error_now => return Err(error),
            Err(error) => {
                arg_error = Some(error);
                let ty = self.callee_type(callee_addrspace);
                Operand::constant(ty, self.module.const_undef(ty))
            }
        };
        let fn_ty = if matches!(self.module.types.get(ty), Type::Function { .. }) {
            ty
        } else if let OperandKind::Function(id) = callee.kind() {
            let declared = self.module.functions[id].ty;
            if !self.module.types.is_valid(declared) {
                let params: Vec<TypeId> = args.iter().map(|arg| arg.ty).collect();
                let fn_ty = self.module.types.function(ret_ty, params.clone(), false);
                self.module.functions[id].ty = fn_ty;
                self.module.functions[id].is_declaration = true;
                debug_assert_eq!(self.module.functions[id].param_count(), 0);
                for ty in params {
                    self.module.functions[id].add_param(None, ty, empty_attributes());
                }
                if report_arg_error_now && let Some(error) = arg_error {
                    return Err(error);
                }
                return Ok(ParsedCall {
                    arg_error,
                    fastmath,
                    calling_conv,
                    attrs,
                    operand_bundles,
                    ret_attrs,
                    ret_ty,
                    fn_ty,
                    callee,
                    args,
                    arg_attrs,
                    varargs,
                });
            }
            // LLParser::resolveFunctionType: the short form's type comes
            // from the written arguments and is never variadic, whatever
            // the callee's declaration says. Opaque pointers let a call's
            // type differ from its callee's.
            let params: Vec<TypeId> = args.iter().map(|arg| arg.ty).collect();
            self.module.types.function(ret_ty, params, false)
        } else {
            let params: Vec<TypeId> = args.iter().map(|arg| arg.ty).collect();
            self.module.types.function(ret_ty, params, false)
        };
        if let OperandKind::Const(id) = callee.kind()
            && is_return_type
            && let ConstKind::InlineAsm(data) = &mut self.module.constants[id].kind
        {
            data.fn_ty = fn_ty;
            // LLParser checks the constraints once the call's function type
            // is known (`InlineAsm::verify`), and reports them at `asm`.
            crate::inline_asm::verify(&self.module.types, fn_ty, &data.constraints)
                .map_err(|message| Error::parse_at(message, callee_span))?;
        }
        let arg_error = match arg_error {
            Some(error) if report_arg_error_now => return Err(error),
            other => other,
        };
        if let OperandKind::Function(id) = callee.kind() {
            let name = self.module.name(self.module.functions[id].name);
            if name.starts_with("llvm.")
                && !self.module.types.is_valid(self.module.functions[id].ty)
            {
                let params = match self.module.types.get(fn_ty) {
                    Type::Function { params, .. } => params.clone(),
                    _ => Vec::new(),
                };
                let function = &mut self.module.functions[id];
                function.ty = fn_ty;
                function.is_declaration = true;
                if function.param_count() == 0 {
                    for ty in params {
                        function.add_param(None, ty, empty_attributes());
                    }
                }
            }
        }
        Ok(ParsedCall {
            arg_error,
            fastmath,
            calling_conv,
            attrs,
            operand_bundles,
            ret_attrs,
            ret_ty,
            fn_ty,
            callee,
            args,
            arg_attrs,
            varargs,
        })
    }

    /// LLParser's check of one call argument against an explicit function
    /// type; a call without one takes its parameters from the arguments.
    fn check_call_argument(
        &self,
        ty: TypeId,
        index: usize,
        arg_ty: TypeId,
        span: Span,
    ) -> Option<Error> {
        let Type::Function {
            params, varargs, ..
        } = self.module.types.get(ty)
        else {
            return None;
        };
        match params.get(index) {
            Some(&expected) if expected != arg_ty => Some(Error::parse_at(
                format!(
                    "argument is not of expected type '{}'",
                    llparser_type_string(&self.module.types, expected)
                ),
                span,
            )),
            None if !varargs => Some(Error::parse_at("too many arguments specified", span)),
            _ => None,
        }
    }

    fn parse_call_attrs(&mut self, attrs: &mut Vec<Attribute>) -> Result<()> {
        let mut misplaced = None;
        let done = |misplaced: Option<Error>| misplaced.map_or(Ok(()), Err);
        loop {
            match self.peek_kind().clone() {
                TokenKind::AttrGroup(value) => {
                    self.advance();
                    self.referenced_attr_groups.insert(value);
                    attrs.push(group_reference_attribute(value));
                }
                // The label of the next block may look like an attribute.
                _ if self.is_label_start() => return done(misplaced),
                TokenKind::Str(_) => attrs.push(self.parse_attribute_token()?),
                TokenKind::Ident(text) if crate::attrs::is_attribute_keyword(&text) => {
                    attrs.push(self.parse_placed_attribute(AttrPlace::Function, &mut misplaced)?);
                }
                _ => return done(misplaced),
            }
        }
    }

    fn parse_operand_bundles(&mut self, function: &mut Function) -> Result<Vec<OperandBundle>> {
        let mut bundles = Vec::new();
        if !self.at_punct('[') {
            return Ok(bundles);
        }
        let span = self.peek().span;
        self.advance();
        if self.at_punct(']') {
            return Err(Error::parse_at(
                "operand bundle set must not be empty",
                span,
            ));
        }
        loop {
            let tag = self.expect_name_string()?;
            self.expect_token('(', "expected '(' in operand bundle")?;
            let mut inputs = Vec::new();
            if !self.at_punct(')') {
                loop {
                    let ty = self.parse_type()?;
                    if matches!(self.module.types.get(ty), Type::Metadata) {
                        let id = self.parse_metadata(Some(function))?;
                        inputs.push(Operand::metadata(ty, id));
                    } else {
                        inputs.push(self.parse_value_forward(function, ty)?);
                    }
                    if !self.eat_punct(',') {
                        break;
                    }
                }
            }
            self.expect_token(')', "expected ',' in input list")?;
            bundles.push(OperandBundle { tag, inputs });
            if !self.eat_punct(',') {
                break;
            }
        }
        self.expect_token(']', "expected ',' in input list")?;
        Ok(bundles)
    }

    fn parse_fastmath(&mut self) -> Result<FastMath> {
        let mut flags = FastMath::default();
        loop {
            match self.peek_kind() {
                TokenKind::Ident(text) if flags.set(text) => self.advance(),
                _ => return Ok(flags),
            }
        }
    }

    fn atomic_implicit_alignment(&self, ty: TypeId) -> Option<u64> {
        let bits = self.module.type_bit_width(ty)?;
        Some(bits.div_ceil(8)).filter(|size| size.is_power_of_two())
    }

    fn checked_atomic_alignment(
        &self,
        explicit: Option<u64>,
        inferred: Option<u64>,
    ) -> Result<Alignment> {
        let align = match explicit {
            Some(value) => value,
            None => inferred.ok_or_else(|| {
                self.error("atomic alignment cannot be inferred for this operand type")
            })?,
        };
        if align == 0 {
            return Err(self.error("alignment must be non-zero"));
        }
        if explicit.is_some() && !align.is_power_of_two() {
            return Err(self.error("alignment is not a power of two"));
        }
        if align > MAX_ALIGNMENT {
            return Err(self.error("huge alignments are not supported yet"));
        }
        Ok(alignment(Some(align)))
    }

    fn parse_optional_align(&mut self) -> Result<Option<u64>> {
        if !self.eat_punct(',') {
            return Ok(None);
        }
        self.expect_ident_is("align")?;
        self.parse_alignment().map(Some)
    }

    /// LLParser::parseOptionalAlignment after `align`: errors are reported at
    /// the number.
    fn parse_alignment(&mut self) -> Result<u64> {
        let token = self.take();
        let Some((value, false, _)) = apsint(&token) else {
            return Err(Error::parse_at("expected integer", token.span));
        };
        check_alignment(u64::try_from(value).unwrap_or(u64::MAX), token.span)
    }

    #[inline(always)]
    fn peek(&self) -> &Token<'a> {
        self.tokens.front()
    }

    #[inline(always)]
    fn peek_kind(&self) -> &TokenKind<'a> {
        &self.peek().kind
    }

    #[inline(always)]
    fn peek_kind_at(&self, offset: usize) -> &TokenKind<'a> {
        &self.tokens.get(offset).kind
    }

    #[inline(always)]
    fn advance(&mut self) {
        if self.tokens.len() < 2 {
            self.fill_window();
        } else if self.finished {
            self.tokens.pop_front();
        } else {
            let token = self.read_token();
            self.tokens.advance(token);
        }
    }

    /// Fills the window when it does not hold two tokens: the input has
    /// ended, or its first tokens are being read.
    #[cold]
    #[inline(never)]
    fn fill_window(&mut self) {
        self.ensure(2);
    }

    #[inline(always)]
    fn take(&mut self) -> Token<'a> {
        if self.tokens.len() < 2 {
            self.peek().clone()
        } else if self.finished {
            self.tokens.pop_front()
        } else {
            let token = self.read_token();
            self.tokens.advance(token)
        }
    }

    #[inline(always)]
    fn at_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    #[inline(always)]
    fn at_punct(&self, ch: char) -> bool {
        matches!(self.peek_kind(), TokenKind::Punct(found) if *found == ch)
    }

    #[inline(always)]
    fn at_ident(&self, text: &str) -> bool {
        matches!(self.peek_kind(), TokenKind::Ident(found) if &**found == text)
    }

    fn at_debug_tag(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Meta(name) if !self.peek().numeric && debug::is_tag(name))
    }

    #[inline(always)]
    fn eat_punct(&mut self, ch: char) -> bool {
        if self.at_punct(ch) {
            if ch == ',' && matches!(self.peek_kind_at(1), TokenKind::Meta(_)) {
                return false;
            }
            self.advance();
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn eat_ident(&mut self, text: &str) -> bool {
        if self.at_ident(text) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_ellipsis(&mut self) -> bool {
        if matches!(self.peek_kind(), TokenKind::Ellipsis) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, ch: char) -> Result<()> {
        if self.eat_punct(ch) {
            Ok(())
        } else {
            Err(self.error(format!("expected `{ch}`")))
        }
    }

    fn expect_ident(&mut self) -> Result<String> {
        let token = self.take();
        match token.kind {
            TokenKind::Ident(text) => Ok(text.into_owned()),
            other => Err(Error::parse_at(
                format!("expected an identifier, found {other:?}"),
                token.span,
            )),
        }
    }

    #[inline(always)]
    /// Reads the keyword `word`, or reports `message`.
    fn expect_word(&mut self, word: &str, message: &str) -> Result<()> {
        if !self.at_ident(word) {
            return Err(self.error(message));
        }
        self.advance();
        Ok(())
    }

    fn expect_ident_is(&mut self, expected: &str) -> Result<()> {
        if self.at_ident(expected) {
            self.advance();
            return Ok(());
        }
        Err(self.error(format!(
            "expected `{expected}`, found {:?}",
            self.peek_kind()
        )))
    }

    fn expect_local(&mut self) -> Result<LocalName<'a>> {
        let token = self.take();
        match token.kind {
            TokenKind::Local(name) => {
                if name.as_bytes().contains(&0) {
                    return Err(Error::parse_at(
                        "NUL character is not allowed in names",
                        token.span,
                    ));
                }
                Ok((name, token.numeric, token.span))
            }
            other => Err(Error::parse_at(
                format!("expected a local name, found {other:?}"),
                token.span,
            )),
        }
    }

    /// Resolves a definition's symbol and advances the shared global/function
    /// numbered-definition sequence. References do not call this.
    fn definition_symbol(
        &mut self,
        name: &str,
        quoted: bool,
        kind: &str,
        span: Span,
    ) -> Result<Symbol> {
        if !is_unnamed_symbol(name, quoted) {
            return Ok(self.module.intern(name));
        }
        if name.is_empty() {
            let slot = u32::try_from(self.next_unnamed)
                .map_err(|_| Error::parse_at(format!("too many unnamed {kind}s"), span))?;
            self.next_unnamed += 1;
            return Ok(self.unnamed_slot_symbol(slot));
        }
        let slot: u32 = name.parse().map_err(|_| {
            Error::parse_at(format!("invalid unnamed {kind} number `{name}`"), span)
        })?;
        if u64::from(slot) < self.next_unnamed {
            return Err(Error::parse_at(
                format!(
                    "{kind} expected to be numbered '@{}' or greater",
                    self.next_unnamed
                ),
                span,
            ));
        }
        self.next_unnamed = u64::from(slot) + 1;
        Ok(self.unnamed_slot_symbol(slot))
    }

    /// `LLParser::getGlobalVal`: a use of `@symbol` has the type of the value,
    /// or that of its first use while nothing defines it.
    fn check_global_reference(&mut self, symbol: Symbol, ty: TypeId, span: Span) -> Result<()> {
        let Type::Pointer(addrspace) = *self.module.types.get(ty) else {
            let message = "global variable reference must have pointer type";
            return Err(self.value_type_error(ty, message, span));
        };
        let global = self.module.global_named(symbol);
        let global = global.map(|id| &self.module.globals[id]);
        let actual = if let Some(global) = global.filter(|g| self.module.types.is_valid(g.ty)) {
            global.addrspace
        } else if let Some(id) = self.defined_function(symbol) {
            self.module.functions[id].addrspace
        } else {
            let first = self.forward_global_types.entry(symbol);
            match *self.module.types.get(first.or_insert((ty, span)).0) {
                Type::Pointer(actual) => actual,
                _ => addrspace,
            }
        };
        if actual == addrspace {
            return Ok(());
        }
        let actual = self.module.types.pointer_in(actual);
        Err(Error::parse_at(
            format!(
                "'@{}' defined with type '{}' but expected '{}'",
                self.global_display_name(symbol),
                self.module.types.display(actual),
                self.module.types.display(ty)
            ),
            span,
        ))
    }

    /// The function `symbol` names once something defines it.
    fn defined_function(&self, symbol: Symbol) -> Option<FuncId> {
        self.module.function_named(symbol).filter(|id| {
            self.current_function == Some(*id)
                || !self.module.functions[*id].is_placeholder
                    && !self.implicit_functions.contains_key(id)
        })
    }

    /// `dso_local_equivalent @symbol`, written at `span` with the name at
    /// `name_span`, as a value of type `ty`. C++ takes a name that nothing
    /// defines yet for one of address space 0, and fails an assertion when it
    /// is another (divergence D-0031).
    fn check_dso_local_equivalent(
        &mut self,
        symbol: Symbol,
        ty: TypeId,
        span: Span,
        name_span: Span,
    ) -> Result<()> {
        let global = self.module.global_named(symbol);
        let global = global.map(|id| &self.module.globals[id]);
        let actual = if let Some(global) = global.filter(|g| self.module.types.is_valid(g.ty)) {
            if !matches!(self.module.types.get(global.ty), Type::Function { .. }) {
                return Err(Error::parse_at(NOT_A_FUNCTION_EQUIVALENT, name_span));
            }
            global.addrspace
        } else if let Some(id) = self.defined_function(symbol) {
            self.module.functions[id].addrspace
        } else {
            self.dso_local_equivalents
                .entry(symbol)
                .or_insert(name_span);
            0
        };
        let actual = self.module.types.pointer_in(actual);
        if ty == actual || !self.module.types.is_valid(ty) {
            return Ok(());
        }
        Err(self.constant_type_mismatch(actual, ty, span))
    }

    fn constant_type_mismatch(&self, actual: TypeId, expected: TypeId, span: Span) -> Error {
        let got = llparser_type_string(&self.module.types, actual);
        let wanted = llparser_type_string(&self.module.types, expected);
        let message =
            format!("constant expression type mismatch: got type '{got}' but expected '{wanted}'");
        self.value_type_error(expected, &message, span)
    }

    /// The order of the forward references in LLParser's maps: the names,
    /// then the numbers.
    fn forward_reference_order(&self, symbol: Symbol) -> (bool, u32, &str) {
        let name = self.module.name(symbol);
        match name.strip_prefix("\0unnamed") {
            Some(slot) => (true, slot.parse::<u32>().unwrap_or(u32::MAX), name),
            None => (false, 0, name),
        }
    }

    /// The `dso_local_equivalent`s written before what they name, as
    /// `validateEndOfModule` resolves them: the numbers first.
    fn check_forward_dso_local_equivalents(&self) -> Result<()> {
        let mut dso_local: Vec<(&Symbol, &Span)> = self.dso_local_equivalents.iter().collect();
        dso_local.sort_by_key(|(symbol, _)| {
            let (is_number, slot, name) = self.forward_reference_order(**symbol);
            (!is_number, slot, name)
        });
        for (&symbol, &span) in dso_local {
            let global = self.module.global_named(symbol);
            let global = global.map(|id| &self.module.globals[id]);
            let addrspace = if let Some(id) = self.defined_function(symbol) {
                self.module.functions[id].addrspace
            } else if let Some(global) = global.filter(|g| self.module.types.is_valid(g.ty)) {
                if !matches!(self.module.types.get(global.ty), Type::Function { .. }) {
                    return Err(Error::parse_at(NOT_A_FUNCTION_EQUIVALENT, span));
                }
                global.addrspace
            } else {
                // C++ prints no number here.
                let name = self.module.name(symbol);
                let name = if name.starts_with('\0') { "" } else { name };
                let what = format!("unknown function '{name}' referenced by");
                return Err(Error::parse_at(
                    format!("{what} dso_local_equivalent"),
                    span,
                ));
            };
            if addrspace != 0 {
                let message = "constant expression type mismatch: got type";
                return Err(Error::parse_at(
                    format!("{message} 'ptr addrspace({addrspace})' but expected 'ptr'"),
                    span,
                ));
            }
        }
        Ok(())
    }

    /// The error for what is used and never defined, as
    /// `validateEndOfModule` reports it: the smallest name, or the smallest
    /// number when all have names. The intrinsics are declared later.
    fn undefined_global(&self) -> Option<Error> {
        let (&symbol, &(_, span)) = self
            .forward_global_types
            .iter()
            .filter(|(symbol, _)| !self.module.name(**symbol).starts_with("llvm."))
            .min_by_key(|(symbol, _)| self.forward_reference_order(**symbol))?;
        let name = self.global_display_name(symbol);
        Some(Error::parse_at(
            format!("use of undefined value '@{name}'"),
            span,
        ))
    }

    /// The name of a global value as written: a number when it has none.
    fn global_display_name(&self, symbol: Symbol) -> &str {
        let name = self.module.name(symbol);
        name.strip_prefix("\0unnamed").unwrap_or(name)
    }

    /// Resolves a forward reference without consuming a definition slot.
    fn reference_symbol(&mut self, name: &str, quoted: bool, span: Span) -> Result<Symbol> {
        if !is_unnamed_symbol(name, quoted) {
            return Ok(self.module.intern(name));
        }
        if name.is_empty() {
            return Err(Error::parse_at("use of undefined value '@'", span));
        }
        let slot: u32 = name.parse().map_err(|_| {
            Error::parse_at(format!("invalid unnamed symbol number `{name}`"), span)
        })?;
        Ok(self.unnamed_slot_symbol(slot))
    }

    fn unnamed_slot_symbol(&mut self, slot: u32) -> Symbol {
        if let Some(symbol) = self.unnamed_symbols.get(&slot) {
            return *symbol;
        }
        let symbol = self.module.intern(&format!("\0unnamed{slot}"));
        self.unnamed_symbols.insert(slot, symbol);
        symbol
    }

    fn expect_global(&mut self) -> Result<(Cow<'a, str>, Span, bool)> {
        let token = self.take();
        match token.kind {
            TokenKind::Global(name) => {
                if name.as_bytes().contains(&0) {
                    return Err(Error::parse_at(
                        "NUL character is not allowed in names",
                        token.span,
                    ));
                }
                Ok((name, token.span, token.quoted))
            }
            other => Err(Error::parse_at(
                format!("expected a global name, found {other:?}"),
                token.span,
            )),
        }
    }

    /// `LLParser::parseUInt32`.
    #[inline(always)]
    fn expect_uint32(&mut self) -> Result<u32> {
        let token = self.take();
        match token.kind {
            TokenKind::Int(value) if !token.negative && value <= u128::from(u32::MAX) => {
                Ok(value as u32)
            }
            _ => uint32(&token),
        }
    }

    /// `LLParser::parseUInt64`: a number that has more bits is the largest.
    #[inline(always)]
    fn expect_uint64(&mut self) -> Result<u64> {
        let token = self.take();
        match apsint(&token) {
            Some((value, false, _)) => Ok(u64::try_from(value).unwrap_or(u64::MAX)),
            _ => Err(Error::parse_at("expected integer", token.span)),
        }
    }

    /// `LLParser::parseOptionalAddrSpace`, after the `addrspace`.
    fn parse_addrspace(&mut self) -> Result<u32> {
        self.expect_token('(', "expected '(' in address space")?;
        if apsint(self.peek()).is_none() {
            return Err(self.error("expected integer or string constant"));
        }
        let span = self.peek().span;
        let value = self.expect_uint32()?;
        if u128::from(value) > MAX_ADDRSPACE {
            return Err(Error::parse_at(
                "invalid address space, must be a 24-bit integer",
                span,
            ));
        }
        self.expect_token(')', "expected ')' in address space")?;
        Ok(value)
    }

    fn expect_string(&mut self) -> Result<String> {
        match self.peek_kind().clone() {
            TokenKind::Str(bytes) => {
                self.advance();
                String::from_utf8(bytes.into_owned())
                    .map_err(|_| self.error("string literal is not valid UTF-8"))
            }
            _ => Err(self.error("expected string constant")),
        }
    }

    fn expect_rc_string(&mut self) -> Result<Arc<str>> {
        let token = self.take();
        let TokenKind::Str(bytes) = token.kind else {
            return Err(Error::parse_at("expected string constant", token.span));
        };
        match bytes {
            Cow::Borrowed(bytes) => {
                let text = core::str::from_utf8(bytes).map_err(|_| {
                    Error::parse_at("string literal is not valid UTF-8", token.span)
                })?;
                Ok(Arc::from(text))
            }
            Cow::Owned(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| {
                    Error::parse_at("string literal is not valid UTF-8", token.span)
                })?;
                Ok(Arc::from(text))
            }
        }
    }

    fn expect_name_string(&mut self) -> Result<String> {
        let bytes = self.expect_string_bytes()?;
        Ok(decode_name_bytes(&bytes))
    }

    /// Reports `message` unless a string comes next.
    fn require_string(&self, message: &str) -> Result<()> {
        if matches!(self.peek_kind(), TokenKind::Str(_)) && !self.is_label_start() {
            return Ok(());
        }
        Err(self.error(message))
    }

    fn expect_string_bytes(&mut self) -> Result<Vec<u8>> {
        let token = self.take();
        match token.kind {
            TokenKind::Str(bytes) => Ok(bytes.into_owned()),
            _ => Err(Error::parse_at("expected string constant", token.span)),
        }
    }

    fn parse_summary_line(&mut self) -> Result<()> {
        self.advance();
        let slot = self.expect_uint32()?;
        self.expect_punct('=')?;
        let label = self.expect_ident()?;
        self.expect_punct(':')?;
        match label.as_str() {
            "flags" => {
                // ModuleSummaryIndex::setFlags adds to what is set, and does not
                // know the bit 4.
                self.summary_text.flags |= self.expect_uint64()? & !4;
                self.summary_text.saw_flags = true;
            }
            "blockcount" => {
                self.summary_text.block_count = self.expect_uint64()?;
                self.summary_text.saw_block_count = true;
            }
            "module" => self.parse_summary_module(slot)?,
            "gv" => self.parse_summary_gv(slot)?,
            "typeid" => self.parse_summary_type_id(slot)?,
            "typeidCompatibleVTable" => self.parse_summary_vtable(slot)?,
            other => {
                return Err(self.error(format!(
                    "expected 'gv', 'module', 'typeid', 'typeidCompatibleVTable', 'flags' or 'blockcount' at the start of summary entry, found `{other}`"
                )));
            }
        }
        Ok(())
    }

    fn parse_summary_module(&mut self, slot: u32) -> Result<()> {
        self.expect_punct('(')?;
        self.expect_ident_is("path")?;
        self.expect_punct(':')?;
        let path = self.expect_string()?;
        self.expect_punct(',')?;
        self.expect_ident_is("hash")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        let mut hash = [0u32; 5];
        for (index, word) in hash.iter_mut().enumerate() {
            if index != 0 {
                self.expect_punct(',')?;
            }
            *word = self.expect_uint32()?;
        }
        self.expect_punct(')')?;
        self.expect_punct(')')?;
        self.summary_text
            .modules
            .push((slot, SummaryModule { path, hash }));
        Ok(())
    }

    fn parse_summary_gv(&mut self, slot: u32) -> Result<()> {
        self.summary_gv_ids.insert(slot);
        self.summary_text.undefined_values.remove(&slot);
        self.summary_text.undefined_aliasees.remove(&slot);
        self.expect_punct('(')?;
        // Where C++ reports an error in the name: at the first summary, or
        // where the entry starts if it has none.
        let mut span = self.peek().span;
        let known_types = self.summary_text.type_entries;
        let mut guid = None;
        let mut name = None;
        if self.eat_ident("name") {
            self.expect_punct(':')?;
            // No global has a name that is not UTF-8.
            let bytes = self.expect_string_bytes()?;
            name = Some(String::from_utf8_lossy(&bytes).into_owned());
        } else if self.eat_ident("guid") {
            self.expect_punct(':')?;
            guid = Some(self.expect_uint64()?);
        } else {
            return Err(self.error("expected name or guid tag"));
        }
        let mut summaries = Vec::new();
        if self.eat_punct(',') {
            if !self.eat_ident("summaries") {
                return Err(self.error("expected 'summaries' here"));
            }
            self.expect_punct(':')?;
            self.expect_punct('(')?;
            span = self.peek().span;
            loop {
                summaries.push(self.parse_summary_value()?);
                if summaries.len() == 1 {
                    self.check_summary_name(name.as_deref(), span)?;
                }
                if !self.eat_punct(',') {
                    break;
                }
            }
            self.expect_punct(')')?;
        }
        self.expect_punct(')')?;
        if summaries.is_empty() {
            self.check_summary_name(name.as_deref(), span)?;
        }
        self.summary_text.gvs.push(SummaryGvText {
            slot,
            guid,
            name,
            known_types,
            summaries,
        });
        Ok(())
    }

    /// Checks that an entry of this name is for a global that was defined or
    /// declared so far.
    fn check_summary_name(&mut self, name: Option<&str>, span: Span) -> Result<()> {
        match name {
            Some(name) if !self.defines_global(name) => Err(Error::parse_at(
                format!("Reference to undefined global \"{name}\""),
                span,
            )),
            _ => Ok(()),
        }
    }

    /// Whether a global of this name was defined or declared so far.
    fn defines_global(&mut self, name: &str) -> bool {
        let symbol = self.module.intern(name);
        let module = &self.module;
        let function = module.function_named(symbol);
        let global = module.global_named(symbol);
        // C++ has no name for `@0`, whose name here can be written, too.
        function.is_some_and(|id| {
            !module.functions[id].is_placeholder
                && !self.implicit_functions.contains_key(&id)
                && !module.is_unnamed_function(id)
        }) || global.is_some_and(|id| {
            module.types.is_valid(module.globals[id].ty) && !module.is_unnamed_global(id)
        })
    }

    fn parse_summary_value(&mut self) -> Result<SummaryValueText> {
        let start = self.peek().span;
        let kind = match self.peek_kind() {
            TokenKind::Ident(kind)
                if matches!(kind.as_ref(), "function" | "variable" | "alias") =>
            {
                kind.to_string()
            }
            _ => return Err(self.error("expected summary type")),
        };
        self.advance();
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        let mut value = SummaryValueText {
            kind,
            ..SummaryValueText::default()
        };
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "module" => value.module_slot = Some(self.parse_summary_slot()?),
                "flags" => value.flags = self.parse_summary_flags()?,
                "insts" => value.insts = self.expect_uint64()?,
                "funcFlags" => value.func_flags = self.parse_summary_func_flags()?,
                "refs" => value.refs = self.parse_summary_refs()?,
                "calls" => value.calls = self.parse_summary_calls()?,
                "varFlags" => self.parse_summary_var_flags(&mut value)?,
                "vTableFuncs" => value.vtable_funcs = self.parse_summary_vtable_funcs()?,
                "aliasee" => {
                    value.aliasee = if self.eat_ident("null") {
                        None
                    } else {
                        let slot = self.parse_summary_slot()?;
                        if !self.summary_gv_ids.contains(&slot) {
                            let undefined = &mut self.summary_text.undefined_aliasees;
                            undefined.entry(slot).or_insert(start);
                        }
                        Some(slot)
                    }
                }
                "typeIdInfo" => self.parse_summary_type_id_info(&mut value)?,
                "allocs" => value.allocs = self.parse_summary_allocs()?,
                "callsites" => value.callsites = self.parse_summary_callsites()?,
                other => return Err(self.error(format!("unknown summary field `{other}`"))),
            }
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        if value.module_slot.is_none() {
            return Err(self.error("summary value is missing its module"));
        }
        Ok(value)
    }

    fn parse_summary_slot(&mut self) -> Result<u32> {
        self.expect_punct('^')?;
        self.expect_uint32()
    }

    /// The number of an entry of a global.
    fn parse_summary_value_slot(&mut self) -> Result<u32> {
        let span = self.peek().span;
        let slot = self.parse_summary_slot()?;
        self.use_summary_value(slot, span);
        Ok(slot)
    }

    /// LLParser::ForwardRefValueInfos: remembers where a number was first
    /// used that has no entry yet.
    fn use_summary_value(&mut self, slot: u32, span: Span) {
        if !self.summary_gv_ids.contains(&slot) {
            let undefined = &mut self.summary_text.undefined_values;
            undefined.entry(slot).or_insert(span);
        }
    }

    fn parse_summary_linkage(&mut self) -> Result<Linkage> {
        let name = self.expect_ident()?;
        Ok(match name.as_str() {
            "external" => Linkage::External,
            "available_externally" => Linkage::AvailableExternally,
            "linkonce" => Linkage::LinkOnce,
            "linkonce_odr" => Linkage::LinkOnceOdr,
            "weak" => Linkage::Weak,
            "weak_odr" => Linkage::WeakOdr,
            "appending" => Linkage::Appending,
            "internal" => Linkage::Internal,
            "private" => Linkage::Private,
            "extern_weak" => Linkage::ExternWeak,
            "common" => Linkage::Common,
            other => return Err(self.error(format!("unknown summary linkage `{other}`"))),
        })
    }

    fn parse_summary_visibility(&mut self) -> Result<Visibility> {
        let name = self.expect_ident()?;
        Ok(match name.as_str() {
            "default" => Visibility::Default,
            "hidden" => Visibility::Hidden,
            "protected" => Visibility::Protected,
            other => return Err(self.error(format!("unknown summary visibility `{other}`"))),
        })
    }

    fn parse_summary_flags(&mut self) -> Result<SummaryFlags> {
        self.expect_punct('(')?;
        let mut flags = SummaryFlags::default();
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "linkage" => flags.linkage = self.parse_summary_linkage()?,
                "visibility" => flags.visibility = self.parse_summary_visibility()?,
                "notEligibleToImport" => {
                    flags.not_eligible_to_import = self.expect_summary_bool()?
                }
                "live" => flags.live = self.expect_summary_bool()?,
                "dsoLocal" => flags.dso_local = self.expect_summary_bool()?,
                "canAutoHide" => flags.can_auto_hide = self.expect_summary_bool()?,
                "importType" => {
                    let name = self.expect_ident()?;
                    flags.import_type = match name.as_str() {
                        "definition" => ImportType::Definition,
                        "declaration" => ImportType::Declaration,
                        other => {
                            return Err(
                                self.error(format!("unknown summary import type `{other}`"))
                            );
                        }
                    };
                }
                "noRenameOnPromotion" => {
                    flags.no_rename_on_promotion = self.expect_summary_bool()?
                }
                other => return Err(self.error(format!("unknown summary flag `{other}`"))),
            }
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(flags)
    }

    fn expect_summary_bool(&mut self) -> Result<bool> {
        // LLParser::parseFlag, which only looks whether the number is zero.
        let token = self.take();
        match apsint(&token) {
            Some((value, false, _)) => Ok(value != 0),
            _ => Err(Error::parse_at("expected integer", token.span)),
        }
    }

    fn parse_summary_func_flags(&mut self) -> Result<u64> {
        self.expect_punct('(')?;
        let mut flags = 0u64;
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            let value = self.expect_summary_bool()?;
            let bit = match key.as_str() {
                "readNone" => 0,
                "readOnly" => 1,
                "noRecurse" => 2,
                "returnDoesNotAlias" => 3,
                "noInline" => 4,
                "alwaysInline" => 5,
                "noUnwind" => 6,
                "mayThrow" => 7,
                "hasUnknownCall" => 8,
                "mustBeUnreachable" => 9,
                other => return Err(self.error(format!("unknown function summary flag `{other}`"))),
            };
            if value {
                flags |= 1 << bit;
            }
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(flags)
    }

    fn parse_summary_var_flags(&mut self, value: &mut SummaryValueText) -> Result<()> {
        self.expect_punct('(')?;
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "readonly" => value.var_readonly = self.expect_summary_bool()?,
                "writeonly" => value.var_writeonly = self.expect_summary_bool()?,
                "constant" => value.var_constant = self.expect_summary_bool()?,
                "vcall_visibility" => {
                    value.vcall_visibility = u8::from(self.expect_summary_bool()?);
                }
                other => return Err(self.error(format!("unknown variable summary flag `{other}`"))),
            }
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(())
    }

    fn parse_summary_vtable_funcs(&mut self) -> Result<Vec<(u32, u64)>> {
        self.expect_punct('(')?;
        let mut funcs = Vec::new();
        loop {
            self.expect_punct('(')?;
            self.expect_ident_is("virtFunc")?;
            self.expect_punct(':')?;
            let slot = self.parse_summary_value_slot()?;
            self.expect_punct(',')?;
            self.expect_ident_is("offset")?;
            self.expect_punct(':')?;
            let offset = self.expect_uint64()?;
            self.expect_punct(')')?;
            funcs.push((slot, offset));
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(funcs)
    }

    fn parse_summary_refs(&mut self) -> Result<Vec<(u32, RefKind)>> {
        self.expect_punct('(')?;
        let mut refs = Vec::new();
        loop {
            let span = self.peek().span;
            let kind = if self.eat_ident("readonly") {
                RefKind::ReadOnly
            } else if self.eat_ident("writeonly") {
                RefKind::WriteOnly
            } else {
                RefKind::Normal
            };
            refs.push((self.parse_summary_slot()?, kind, span));
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        // In the order of LLParser, which sorts them before it notes the ones
        // that are not defined so far.
        refs.sort_by_key(|&(_, kind, _)| kind as u8);
        for &(slot, _, span) in &refs {
            self.use_summary_value(slot, span);
        }
        Ok(refs
            .into_iter()
            .map(|(slot, kind, _)| (slot, kind))
            .collect())
    }

    fn parse_summary_calls(&mut self) -> Result<Vec<(u32, u8, bool)>> {
        self.expect_punct('(')?;
        let mut calls = Vec::new();
        loop {
            self.expect_punct('(')?;
            self.expect_ident_is("callee")?;
            self.expect_punct(':')?;
            let slot = self.parse_summary_value_slot()?;
            let mut hotness = 0;
            let mut tail = false;
            while self.eat_punct(',') {
                let key = self.expect_ident()?;
                self.expect_punct(':')?;
                match key.as_str() {
                    "hotness" => {
                        let name = self.expect_ident()?;
                        hotness = match name.as_str() {
                            "unknown" => 0,
                            "cold" => 1,
                            "none" => 2,
                            "hot" => 3,
                            "critical" => 4,
                            other => {
                                return Err(
                                    self.error(format!("unknown summary hotness `{other}`"))
                                );
                            }
                        };
                    }
                    "relbf" => {
                        self.expect_uint64()?;
                    }
                    "tail" => tail = self.expect_summary_bool()?,
                    other => return Err(self.error(format!("unknown call field `{other}`"))),
                }
            }
            self.expect_punct(')')?;
            calls.push((slot, hotness, tail));
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(calls)
    }

    fn parse_summary_vfunc_id(&mut self) -> Result<(SummaryTypeText, u64)> {
        self.expect_ident_is("vFuncId")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        let span = self.peek().span;
        let ty = if self.at_punct('^') {
            SummaryTypeText::Slot(self.parse_summary_slot()?, span)
        } else {
            self.expect_ident_is("guid")?;
            self.expect_punct(':')?;
            SummaryTypeText::Guid(self.expect_uint64()?)
        };
        self.expect_punct(',')?;
        self.expect_ident_is("offset")?;
        self.expect_punct(':')?;
        let offset = self.expect_uint64()?;
        self.expect_punct(')')?;
        Ok((ty, offset))
    }

    fn parse_summary_type_id_info(&mut self, value: &mut SummaryValueText) -> Result<()> {
        self.expect_punct('(')?;
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            self.expect_punct('(')?;
            match key.as_str() {
                "typeTests" => loop {
                    let span = self.peek().span;
                    value.type_tests.push(if self.at_punct('^') {
                        SummaryTypeText::Slot(self.parse_summary_slot()?, span)
                    } else {
                        SummaryTypeText::Guid(self.expect_uint64()?)
                    });
                    if !self.eat_punct(',') {
                        break;
                    }
                },
                "typeTestAssumeVCalls" => loop {
                    value
                        .type_test_assume_vcalls
                        .push(self.parse_summary_vfunc_id()?);
                    if !self.eat_punct(',') {
                        break;
                    }
                },
                "typeCheckedLoadVCalls" => loop {
                    value
                        .type_checked_load_vcalls
                        .push(self.parse_summary_vfunc_id()?);
                    if !self.eat_punct(',') {
                        break;
                    }
                },
                "typeTestAssumeConstVCalls" => loop {
                    value
                        .type_test_assume_const_vcalls
                        .push(self.parse_summary_const_vcall()?);
                    if !self.eat_punct(',') {
                        break;
                    }
                },
                "typeCheckedLoadConstVCalls" => loop {
                    value
                        .type_checked_load_const_vcalls
                        .push(self.parse_summary_const_vcall()?);
                    if !self.eat_punct(',') {
                        break;
                    }
                },
                other => return Err(self.error(format!("unknown type id info `{other}`"))),
            }
            self.expect_punct(')')?;
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(())
    }

    fn parse_summary_const_vcall(&mut self) -> Result<(SummaryTypeText, u64, Vec<u64>)> {
        self.expect_punct('(')?;
        let (slot, offset) = self.parse_summary_vfunc_id()?;
        let mut args = Vec::new();
        if self.eat_punct(',') {
            self.expect_ident_is("args")?;
            self.expect_punct(':')?;
            args = self.parse_summary_u64_list()?;
        }
        self.expect_punct(')')?;
        Ok((slot, offset, args))
    }

    fn parse_summary_u64_list(&mut self) -> Result<Vec<u64>> {
        self.expect_punct('(')?;
        let mut values = Vec::new();
        if !self.at_punct(')') {
            loop {
                values.push(self.expect_uint64()?);
                if !self.eat_punct(',') {
                    break;
                }
            }
        }
        self.expect_punct(')')?;
        Ok(values)
    }

    fn parse_summary_alloc_type(&mut self) -> Result<u8> {
        let name = self.expect_ident()?;
        Ok(match name.as_str() {
            "none" => 0,
            "notcold" => 1,
            "cold" => 2,
            "hot" => 4,
            other => return Err(self.error(format!("unknown allocation type `{other}`"))),
        })
    }

    fn parse_summary_allocs(&mut self) -> Result<Vec<AllocInfo>> {
        self.expect_punct('(')?;
        let mut allocs = Vec::new();
        loop {
            self.expect_punct('(')?;
            self.expect_ident_is("versions")?;
            self.expect_punct(':')?;
            self.expect_punct('(')?;
            let mut versions = Vec::new();
            if !self.at_punct(')') {
                loop {
                    versions.push(self.parse_summary_alloc_type()?);
                    if !self.eat_punct(',') {
                        break;
                    }
                }
            }
            self.expect_punct(')')?;
            self.expect_punct(',')?;
            self.expect_ident_is("memProf")?;
            self.expect_punct(':')?;
            self.expect_punct('(')?;
            let mut mibs = Vec::new();
            loop {
                self.expect_punct('(')?;
                self.expect_ident_is("type")?;
                self.expect_punct(':')?;
                let alloc_type = self.parse_summary_alloc_type()?;
                self.expect_punct(',')?;
                self.expect_ident_is("stackIds")?;
                self.expect_punct(':')?;
                let stack_ids = self.parse_summary_u64_list()?;
                self.expect_punct(')')?;
                mibs.push(MibInfo {
                    alloc_type,
                    stack_ids,
                });
                if self.eat_punct(',') {
                    continue;
                }
                self.expect_punct(')')?;
                break;
            }
            self.expect_punct(')')?;
            allocs.push(AllocInfo { versions, mibs });
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(allocs)
    }

    fn parse_summary_callsites(&mut self) -> Result<Vec<SummaryCallsiteText>> {
        self.expect_punct('(')?;
        let mut sites = Vec::new();
        loop {
            self.expect_punct('(')?;
            self.expect_ident_is("callee")?;
            self.expect_punct(':')?;
            let callee = if self.eat_ident("null") {
                None
            } else {
                Some(self.parse_summary_value_slot()?)
            };
            self.expect_punct(',')?;
            self.expect_ident_is("clones")?;
            self.expect_punct(':')?;
            let clones = self.parse_summary_u64_list()?;
            self.expect_punct(',')?;
            self.expect_ident_is("stackIds")?;
            self.expect_punct(':')?;
            let stack_ids = self.parse_summary_u64_list()?;
            self.expect_punct(')')?;
            sites.push(SummaryCallsiteText {
                callee,
                clones,
                stack_ids,
            });
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        Ok(sites)
    }

    fn parse_summary_type_id(&mut self, slot: u32) -> Result<()> {
        self.expect_punct('(')?;
        self.expect_ident_is("name")?;
        self.expect_punct(':')?;
        let name = self.expect_name_string()?;
        self.expect_punct(',')?;
        self.expect_ident_is("summary")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        self.expect_ident_is("typeTestRes")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        // getOrInsertTypeIdSummary: a second entry of a name adds to the first.
        let text = &mut self.summary_text;
        let guid = crate::summary::type_id_guid(&name);
        let types = &mut text.type_ids;
        let found = text
            .type_id_index
            .find(guid, types.len(), |index| types[index].name == name);
        let index = found.unwrap_or_else(|index| {
            types.push(TypeIdSummary {
                guid,
                name,
                ..TypeIdSummary::default()
            });
            index
        });
        let mut type_id = std::mem::take(&mut types[index]);
        text.type_slots
            .insert(slot, text.type_entries, type_id.guid);
        text.type_entries += 1;
        loop {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "kind" => {
                    let name = self.expect_ident()?;
                    type_id.kind = match name.as_str() {
                        "unsat" => 0,
                        "byteArray" => 1,
                        "inline" => 2,
                        "single" => 3,
                        "allOnes" => 4,
                        "unknown" => 5,
                        other => {
                            return Err(self.error(format!("unknown type test kind `{other}`")));
                        }
                    };
                }
                "sizeM1BitWidth" => {
                    type_id.size_m1_bit_width = self.expect_uint64()?;
                }
                "alignLog2" => type_id.align_log2 = self.expect_uint64()?,
                "sizeM1" => type_id.size_m1 = self.expect_uint64()?,
                "bitMask" => type_id.bit_mask = self.expect_uint64()?,
                "inlineBits" => type_id.inline_bits = self.expect_uint64()?,
                other => return Err(self.error(format!("unknown type test field `{other}`"))),
            }
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        if self.eat_punct(',') {
            self.expect_ident_is("wpdResolutions")?;
            self.expect_punct(':')?;
            self.expect_punct('(')?;
            loop {
                type_id.wpd.push(self.parse_summary_wpd_resolution()?);
                if self.eat_punct(',') {
                    continue;
                }
                self.expect_punct(')')?;
                break;
            }
        }
        self.expect_punct(')')?;
        self.expect_punct(')')?;
        self.summary_text.type_ids[index] = type_id;
        Ok(())
    }

    fn parse_summary_wpd_resolution(&mut self) -> Result<WpdResolution> {
        self.expect_punct('(')?;
        self.expect_ident_is("offset")?;
        self.expect_punct(':')?;
        let offset = self.expect_uint64()?;
        self.expect_punct(',')?;
        self.expect_ident_is("wpdRes")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        self.expect_ident_is("kind")?;
        self.expect_punct(':')?;
        let kind_name = self.expect_ident()?;
        let mut wpd = WpdResolution {
            offset,
            kind: match kind_name.as_str() {
                "indir" => 0,
                "singleImpl" => 1,
                "branchFunnel" => 2,
                other => return Err(self.error(format!("unknown wpd kind `{other}`"))),
            },
            ..WpdResolution::default()
        };
        while self.eat_punct(',') {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "singleImplName" => {
                    wpd.single_impl_name = Some(self.expect_name_string()?);
                }
                "resByArg" => {
                    self.expect_punct('(')?;
                    loop {
                        wpd.by_arg.push(self.parse_summary_wpd_by_arg()?);
                        if self.eat_punct(',') {
                            continue;
                        }
                        self.expect_punct(')')?;
                        break;
                    }
                }
                other => return Err(self.error(format!("unknown wpd field `{other}`"))),
            }
        }
        self.expect_punct(')')?;
        self.expect_punct(')')?;
        Ok(wpd)
    }

    fn parse_summary_wpd_by_arg(&mut self) -> Result<WpdByArg> {
        self.expect_ident_is("args")?;
        self.expect_punct(':')?;
        let args = self.parse_summary_u64_list()?;
        self.expect_punct(',')?;
        self.expect_ident_is("byArg")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        self.expect_ident_is("kind")?;
        self.expect_punct(':')?;
        let kind_name = self.expect_ident()?;
        let mut by_arg = WpdByArg {
            args,
            kind: match kind_name.as_str() {
                "indir" => 0,
                "uniformRetVal" => 1,
                "uniqueRetVal" => 2,
                "virtualConstProp" => 3,
                other => return Err(self.error(format!("unknown wpd by-arg kind `{other}`"))),
            },
            ..WpdByArg::default()
        };
        while self.eat_punct(',') {
            let key = self.expect_ident()?;
            self.expect_punct(':')?;
            match key.as_str() {
                "info" => by_arg.info = self.expect_uint64()?,
                "byte" => by_arg.byte = self.expect_uint64()?,
                "bit" => by_arg.bit = self.expect_uint64()?,
                other => return Err(self.error(format!("unknown wpd by-arg field `{other}`"))),
            }
        }
        self.expect_punct(')')?;
        Ok(by_arg)
    }

    fn parse_summary_vtable(&mut self, slot: u32) -> Result<()> {
        self.expect_punct('(')?;
        self.expect_ident_is("name")?;
        self.expect_punct(':')?;
        let name = self.expect_name_string()?;
        self.expect_punct(',')?;
        self.expect_ident_is("summary")?;
        self.expect_punct(':')?;
        self.expect_punct('(')?;
        // getOrInsertTypeIdCompatibleVtableSummary: a second entry of a name
        // adds to the first.
        let text = &mut self.summary_text;
        let guid = crate::summary::type_id_guid(&name);
        text.type_slots.insert(slot, text.type_entries, guid);
        text.type_entries += 1;
        let vtables = &mut text.vtables;
        let found = text
            .vtable_index
            .find(guid, vtables.len(), |index| vtables[index].name == name);
        let index = found.unwrap_or_else(|index| {
            vtables.push(SummaryVtableText {
                guid,
                name,
                entries: Vec::new(),
            });
            index
        });
        let known = text.gvs.len();
        loop {
            self.expect_punct('(')?;
            self.expect_ident_is("offset")?;
            self.expect_punct(':')?;
            let offset = self.expect_uint64()?;
            self.expect_punct(',')?;
            let ref_slot = self.parse_summary_value_slot()?;
            self.expect_punct(')')?;
            self.summary_text.vtables[index]
                .entries
                .push((offset, ref_slot, known));
            if self.eat_punct(',') {
                continue;
            }
            self.expect_punct(')')?;
            break;
        }
        self.expect_punct(')')?;
        Ok(())
    }

    fn finalize_summary(&mut self) -> Result<()> {
        let text = std::mem::take(&mut self.summary_text);
        if text.modules.is_empty()
            && text.gvs.is_empty()
            && text.type_ids.is_empty()
            && text.vtables.is_empty()
            && !text.saw_flags
            && !text.saw_block_count
        {
            return Ok(());
        }
        // LLParser::validateEndOfIndex.
        for undefined in [&text.undefined_values, &text.undefined_aliasees] {
            if let Some((slot, span)) = undefined.iter().min_by_key(|(slot, _)| **slot) {
                return Err(Error::parse_at(
                    format!("use of undefined summary '^{slot}'"),
                    *span,
                ));
            }
        }
        let mut modules = text.modules;
        modules.sort_by(|a, b| a.1.path.cmp(&b.1.path));
        let module_slots: FastHashMap<u32, u32> = modules
            .iter()
            .enumerate()
            .map(|(index, (slot, _))| (*slot, index as u32))
            .collect();
        let modules: Vec<SummaryModule> = modules.into_iter().map(|(_, module)| module).collect();

        let mut slot_guids = SummarySlots::default();
        let mut attached_guids = FastHashMap::default();
        let mut guids = Vec::with_capacity(text.gvs.len());
        for (position, gv) in text.gvs.iter().enumerate() {
            let guid = if let Some(guid) = gv.guid {
                guid
            } else if let Some(name) = &gv.name {
                self.summary_guid_for_name(name, &mut attached_guids)
            } else {
                gv.slot as u64
            };
            slot_guids.insert(gv.slot, position, guid);
            guids.push(guid);
        }
        let mut undefined_type: Option<(u32, Span)> = None;

        let mut entries: Vec<GlobalSummary> = Vec::new();
        let mut entry_by_guid: FastHashMap<u64, usize> = FastHashMap::default();
        for (position, (gv, &guid)) in text.gvs.iter().zip(&guids).enumerate() {
            let index = *entry_by_guid.entry(guid).or_insert_with(|| {
                entries.push(GlobalSummary {
                    guid,
                    name: None,
                    summaries: Vec::new(),
                });
                entries.len() - 1
            });
            if let Some(name) = &gv.name {
                entries[index].name = Some(self.module.intern(name));
            }
            for raw in &gv.summaries {
                let module = module_slots
                    .get(&raw.module_slot.unwrap_or(u32::MAX))
                    .copied()
                    .ok_or_else(|| self.error("summary references an unknown module"))?;
                let kind = match raw.kind.as_str() {
                    "function" => SummaryKind::Function { insts: raw.insts },
                    "variable" => SummaryKind::Variable {
                        readonly: raw.var_readonly,
                        writeonly: raw.var_writeonly,
                        constant: raw.var_constant,
                        vcall_visibility: raw.vcall_visibility,
                        vtable_funcs: raw
                            .vtable_funcs
                            .iter()
                            .map(|(slot, offset)| {
                                Ok((
                                    slot_guids.global(*slot, position).ok_or_else(|| {
                                        self.error("vtable references an unknown summary")
                                    })?,
                                    *offset,
                                ))
                            })
                            .collect::<Result<Vec<_>>>()?,
                    },
                    "alias" => SummaryKind::Alias {
                        aliasee: raw
                            .aliasee
                            .map(|slot| {
                                slot_guids.global(slot, position).ok_or_else(|| {
                                    self.error("alias references an unknown summary")
                                })
                            })
                            .transpose()?,
                    },
                    other => unreachable!("validated summary kind {other}"),
                };
                let mut refs = raw
                    .refs
                    .iter()
                    .map(|(slot, kind)| {
                        Ok(SummaryRef {
                            guid: slot_guids.global(*slot, position).ok_or_else(|| {
                                self.error("summary ref references an unknown value")
                            })?,
                            kind: *kind,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                refs.sort_by_key(|reference| match reference.kind {
                    RefKind::Normal => 0,
                    RefKind::ReadOnly => 1,
                    RefKind::WriteOnly => 2,
                });
                let calls = raw
                    .calls
                    .iter()
                    .map(|(slot, hotness, tail)| {
                        Ok(SummaryCall {
                            guid: slot_guids.global(*slot, position).ok_or_else(|| {
                                self.error("summary call references an unknown value")
                            })?,
                            hotness: *hotness,
                            tail: *tail,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mut resolve_type = |ty: &SummaryTypeText| match *ty {
                    SummaryTypeText::Guid(guid) => guid,
                    SummaryTypeText::Slot(slot, span) => {
                        let guid = text.type_slots.next_type(slot, gv.known_types);
                        let new = (slot, span.start);
                        if guid.is_none()
                            && undefined_type.is_none_or(|(slot, span)| new < (slot, span.start))
                        {
                            undefined_type = Some((slot, span));
                        }
                        guid.unwrap_or_default()
                    }
                };
                let type_tests = raw.type_tests.iter().map(&mut resolve_type).collect();
                let type_test_assume_vcalls = raw
                    .type_test_assume_vcalls
                    .iter()
                    .map(|(slot, offset)| (resolve_type(slot), *offset))
                    .collect();
                let type_checked_load_vcalls = raw
                    .type_checked_load_vcalls
                    .iter()
                    .map(|(slot, offset)| (resolve_type(slot), *offset))
                    .collect();
                let type_test_assume_const_vcalls = raw
                    .type_test_assume_const_vcalls
                    .iter()
                    .map(|(slot, offset, args)| (resolve_type(slot), *offset, args.clone()))
                    .collect();
                let type_checked_load_const_vcalls = raw
                    .type_checked_load_const_vcalls
                    .iter()
                    .map(|(slot, offset, args)| (resolve_type(slot), *offset, args.clone()))
                    .collect();
                let callsites = raw
                    .callsites
                    .iter()
                    .map(|site| {
                        Ok(CallsiteInfo {
                            callee: site
                                .callee
                                .map(|slot| {
                                    slot_guids.global(slot, position).ok_or_else(|| {
                                        self.error("callsite references an unknown value")
                                    })
                                })
                                .transpose()?,
                            clones: site.clones.clone(),
                            stack_ids: site.stack_ids.clone(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                entries[index].summaries.push(ValueSummary {
                    module,
                    flags: raw.flags,
                    kind,
                    refs,
                    func_flags: raw.func_flags,
                    calls,
                    type_tests,
                    type_test_assume_vcalls,
                    type_checked_load_vcalls,
                    type_test_assume_const_vcalls,
                    type_checked_load_const_vcalls,
                    allocs: raw.allocs.clone(),
                    callsites,
                });
            }
        }

        let mut type_ids = text.type_ids;
        for type_id in &mut type_ids {
            type_id.sort_resolutions();
        }
        let type_id_vtables = text
            .vtables
            .into_iter()
            .map(|vtable| {
                Ok(TypeIdCompatibleVtable {
                    guid: vtable.guid,
                    name: vtable.name,
                    entries: vtable
                        .entries
                        .iter()
                        .map(|(offset, slot, known)| {
                            Ok((
                                *offset,
                                slot_guids.global(*slot, *known).ok_or_else(|| {
                                    self.error("typeidCompatibleVTable references an unknown value")
                                })?,
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        if let Some((slot, span)) = undefined_type {
            return Err(Error::parse_at(
                format!("use of undefined type id summary '^{slot}'"),
                span,
            ));
        }

        let combined = self.module.globals.is_empty() && self.module.functions.is_empty();
        self.module.summary = Some(ModuleSummary {
            modules,
            flags: text.flags,
            block_count: text.block_count,
            entries,
            type_ids,
            type_id_vtables,
            combined,
        });
        Ok(())
    }

    /// The GUID of a summary entry that gives only a name. `known` keeps
    /// that of each name, as many entries may share one.
    fn summary_guid_for_name(&mut self, name: &str, known: &mut FastHashMap<Symbol, u64>) -> u64 {
        let symbol = self.module.intern(name);
        let module = &self.module;
        *known.entry(symbol).or_insert_with(|| {
            if let Some(global) = module.global_named(symbol) {
                module.global_guid(global)
            } else if let Some(function) = module.function_named(symbol) {
                module.function_guid(function)
            } else {
                0
            }
        })
    }

    fn parse_metadata_attachment(&mut self) -> Result<MetadataAttachment> {
        let token = self.take();
        let kind = match token.kind {
            TokenKind::Meta(kind) => {
                if token.numeric {
                    return Err(Error::parse_at(
                        "metadata attachment kind must be a name",
                        token.span,
                    ));
                }
                if token.quoted {
                    decode_name_bytes(kind.as_bytes())
                } else {
                    unescape_lexed_name(&kind)
                }
            }
            TokenKind::MetaStr(bytes) => decode_name_bytes(&bytes),
            _ => {
                return Err(Error::parse_at(
                    "expected a metadata attachment kind",
                    token.span,
                ));
            }
        };
        let node = self.parse_node()?;
        Ok(MetadataAttachment { kind, node })
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error::parse_at(message, self.peek().span)
    }
}

/// The error at the number of a `!number` that does not fit.
fn metadata_number_error(mut span: Span) -> Error {
    span.start += 1;
    Error::parse_at("expected 32-bit integer (too large)", span)
}

const NOT_A_BASIC_BLOCK: &str = "referenced value is not a basic block";
const BLOCK_ADDRESS_OF_DECLARATION: &str = "cannot take blockaddress inside a declaration";

const NOT_A_FUNCTION_EQUIVALENT: &str =
    "expected a function, alias to function, or ifunc in dso_local_equivalent";

/// The constant expressions LLParser::parseValID names in "<op> constexprs
/// are no longer supported".
fn is_removed_constexpr(name: &str) -> bool {
    matches!(
        name,
        "extractvalue"
            | "insertvalue"
            | "udiv"
            | "sdiv"
            | "urem"
            | "srem"
            | "fadd"
            | "fsub"
            | "fmul"
            | "fdiv"
            | "frem"
            | "and"
            | "or"
            | "lshr"
            | "ashr"
            | "shl"
            | "mul"
            | "fneg"
            | "select"
            | "zext"
            | "sext"
            | "fptrunc"
            | "fpext"
            | "uitofp"
            | "sitofp"
            | "fptoui"
            | "fptosi"
            | "icmp"
            | "fcmp"
    )
}

/// LLParser's isValidVisibilityForLinkage and
/// isValidDLLStorageClassForLinkage.
fn check_local_linkage(
    linkage: Linkage,
    visibility: Visibility,
    dll_storage: DllStorageClass,
    span: Span,
) -> Result<()> {
    if !matches!(linkage, Linkage::Private | Linkage::Internal) {
        return Ok(());
    }
    if visibility != Visibility::Default {
        return Err(Error::parse_at(
            "symbol with local linkage must have default visibility",
            span,
        ));
    }
    if dll_storage != DllStorageClass::None {
        return Err(Error::parse_at(
            "symbol with local linkage cannot have a DLL storage class",
            span,
        ));
    }
    Ok(())
}

fn is_debug_typed_value_start(text: &str) -> bool {
    if let Some(bits) = text.strip_prefix('i')
        && !bits.is_empty()
        && bits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return true;
    }
    matches!(
        text,
        "ptr"
            | "float"
            | "double"
            | "half"
            | "bfloat"
            | "x86_fp80"
            | "fp128"
            | "ppc_fp128"
            | "label"
            | "token"
            | "metadata"
            | "x86_mmx"
            | "x86_amx"
    )
}

fn is_debug_intrinsic(module: &Module, kind: &InstKind) -> bool {
    let InstKind::Call { data, .. } = kind else {
        return false;
    };
    let OperandKind::Function(id) = data.callee.kind() else {
        return false;
    };
    module.functions.try_get(id).is_some_and(|function| {
        matches!(
            module.name(function.name),
            "llvm.dbg.addr"
                | "llvm.dbg.assign"
                | "llvm.dbg.declare"
                | "llvm.dbg.label"
                | "llvm.dbg.value"
        )
    })
}

fn mask_int(value: u128, bits: u32) -> u128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        value
    } else {
        value & ((1u128 << bits) - 1)
    }
}

/// LLParser `sortUseListOrder`: the checks on the number of uses, in order.
fn check_use_count(count: usize, indexes: usize, span: Span) -> Result<()> {
    if count == 0 {
        return Err(Error::parse_at("value has no uses", span));
    }
    if count == 1 {
        return Err(Error::parse_at("value only has one use", span));
    }
    if indexes != count {
        return Err(Error::parse_at(
            format!("wrong number of indexes, expected {count}"),
            span,
        ));
    }
    Ok(())
}

/// Uses of each block, by block index, when LLParser reaches `uselistorder
/// label`: one per terminator operand that names it. A `blockaddress` of this
/// function is still a placeholder then (it is resolved when the function
/// ends), and a phi keeps its blocks outside the operand list, so neither
/// counts.
fn block_use_counts(function: &Function) -> Vec<usize> {
    let mut counts = vec![0; function.blocks.len()];
    let mut add = |dest: BlockId| counts[dest.index()] += 1;
    for (_, current) in function.blocks_in_order() {
        let Some(&last) = current.insts.last() else {
            continue;
        };
        match &function.insts[last].kind {
            InstKind::Br { dest } => add(*dest),
            InstKind::CondBr {
                then_block,
                else_block,
                ..
            } => {
                add(*then_block);
                add(*else_block);
            }
            InstKind::Switch { default, cases, .. } => {
                add(*default);
                for (_, dest) in cases.iter() {
                    add(*dest);
                }
            }
            InstKind::IndirectBr { destinations, .. } => {
                for dest in destinations.iter() {
                    add(*dest);
                }
            }
            InstKind::Invoke {
                normal_dest,
                unwind_dest,
                ..
            } => {
                add(*normal_dest);
                add(*unwind_dest);
            }
            InstKind::CallBr {
                default_dest,
                indirect_dests,
                ..
            } => {
                add(*default_dest);
                for dest in indirect_dests.iter() {
                    add(*dest);
                }
            }
            InstKind::CatchSwitch { data } => {
                for dest in data.handlers.iter() {
                    add(*dest);
                }
                if let Some(dest) = data.unwind_dest {
                    add(dest);
                }
            }
            InstKind::CatchRet { successor, .. } => add(*successor),
            InstKind::CleanupRet {
                unwind_dest: Some(dest),
                ..
            } => add(*dest),
            _ => {}
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{print_module, verify_module};

    #[test]
    fn the_start_of_the_metadata_is_estimated() {
        let functions = |count: usize| {
            (0..count)
                .map(|n| format!("define void @f{n}() {{\n  ret void, !dbg !{n}\n}}\n"))
                .collect::<String>()
        };
        let metadata = |count: usize| {
            (0..count)
                .map(|n| format!("!{n} = !{{i32 {n}}}\n"))
                .collect::<String>()
        };
        for (before, after) in [(0, 5000), (300, 5000), (5000, 5000), (5000, 300), (5000, 0)] {
            let source = functions(before);
            let start = source.len();
            let source = source + &metadata(after);
            let found = estimate_metadata_start(&source);
            assert!(found.abs_diff(start) <= 4096, "{found} for {start}");
        }
        // The estimate may be off elsewhere, but it stays inside the source.
        for source in [
            String::new(),
            "x".repeat(10_000),
            "\n".repeat(10_000),
            metadata(500) + &functions(5000),
            functions(500) + &"x".repeat(100_000),
            metadata(500) + &"\u{e9}".repeat(10_000),
        ] {
            assert!(estimate_metadata_start(&source) <= source.len());
        }
    }

    #[test]
    fn mangle_matches_agrees_with_mangle_type() {
        let mut types = crate::ty::TypeTable::new();
        let i8_ty = types.int(8);
        let i32_ty = types.int(32);
        let ptr = types.pointer();
        let array = types.array(i8_ty, 3);
        let vector = types.vector(i32_ty, 4, false);
        let structure = types.intern(Type::Struct {
            fields: vec![i8_ty, array],
            packed: false,
            name: None,
        });
        let target = types.intern(Type::Target {
            name: "spirv.Type".into(),
            types: vec![i8_ty],
            ints: vec![1, 2],
        });
        let function = types.function(ptr, vec![i8_ty, vector, structure], true);
        for ty in [i8_ty, ptr, array, vector, structure, target, function] {
            let text = mangle_type(&types, ty);
            assert_eq!(
                mangle_type_matches(&types, ty, &text),
                Some(text.len()),
                "{text}"
            );
            assert_eq!(
                mangle_type_matches(&types, ty, &format!("{text}tail")),
                Some(text.len()),
                "{text}"
            );
            assert_eq!(mangle_type_matches(&types, ty, "!"), None, "{text}");
        }
    }

    #[test]
    fn failed_pointer_candidates_do_not_queue_a_wide_struct() {
        let mut types = crate::ty::TypeTable::new();
        let i8_ty = types.int(8);
        let wide = types.intern(Type::Struct {
            fields: vec![i8_ty; 20_000],
            packed: false,
            name: None,
        });
        let text = "p0sl_x".repeat(20_000);
        let mut search = 0;
        while let Some(offset) = text[search..].find("p0") {
            let after = search + offset + "p0".len();
            assert_eq!(mangle_type_matches(&types, wide, &text[after..]), None);
            search = after;
        }
    }

    #[test]
    fn implicit_atomic_alignment_tracks_layout_directives() {
        let aligns = |layout: &str| {
            let source = format!(
                "target datalayout = \"{layout}\"\n\
                 define void @f(ptr %p) {{\n  \
                 %a = cmpxchg ptr %p, ptr null, ptr null seq_cst seq_cst\n  ret void\n}}\n"
            );
            let module = parse_module(&source).expect("parse layout directive");
            let mut aligns = Vec::new();
            for (_, function) in module.functions.iter() {
                for (_, inst) in function.insts.iter() {
                    if let InstKind::CmpXchg { data } = &inst.kind {
                        aligns.push(crate::inst::alignment_value(data.align));
                    }
                }
            }
            aligns
        };
        assert_eq!(aligns("e-p:64:64"), vec![Some(8)]);
        assert_eq!(aligns("e-p:32:32"), vec![Some(4)]);
        // LLParser takes the layout only before the first other entity.
        let error =
            parse_module("define void @f() {\n  ret void\n}\ntarget datalayout = \"e-p:32:32\"\n")
                .expect_err("a layout after a function");
        assert_eq!(error.message, "expected top-level entity");
    }

    #[test]
    fn deeply_nested_types_mangle_without_recursion() {
        let mut types = crate::ty::TypeTable::new();
        let mut id = types.int(8);
        for _ in 0..100_000 {
            id = types.array(id, 1);
        }
        let text = mangle_type(&types, id);
        assert!(text.starts_with("a1a1"));
        assert!(text.ends_with("i8"));
        assert_eq!(text.len(), 200_002);
    }

    #[test]
    fn atomic_explicit_alignment_skips_struct_layout() {
        // DataLayout::parse rejects a zero ABI alignment, as C++ does, so no
        // layout can make the struct's own alignment fail.
        let error =
            parse_module("target datalayout = \"i32:0\"\n").expect_err("a zero ABI alignment");
        assert_eq!(error.message, "ABI alignment must be non-zero");
        let source = r#"
define void @rmw(ptr %p) {
entry:
  %a = load atomic { i32 }, ptr %p seq_cst, align 4
  ret void
}
define void @cmpxchg_fn(ptr %p) {
entry:
  %r = cmpxchg ptr %p, { i32 } zeroinitializer, { i32 } zeroinitializer seq_cst seq_cst, align 4
  ret void
}
"#;
        let module = parse_module(source).expect("explicit alignment skips struct layout");
        verify_module(&module).expect_err("struct atomics must fail verification");
    }

    #[test]
    fn rejects_zero_alloca_alignment() {
        let source = "define void @f() {\nentry:\n  %p = alloca i32, align 0\n  ret void\n}\n";
        let error = parse_module(source).expect_err("zero alignment must fail");
        assert!(
            error.message.contains("alignment is not a power of two"),
            "{error:?}"
        );
    }

    #[test]
    fn rejects_zero_inferred_alloca_alignment() {
        let source = "target datalayout = \"i32:0\"\ndefine void @f() {\nentry:\n  %p = alloca i32\n  ret void\n}\n";
        let error = parse_module(source).expect_err("zero inferred alignment must fail");
        assert!(error.message.contains("alignment"), "{error:?}");
    }

    #[test]
    fn rejects_zero_inferred_atomic_alignment() {
        let source = "define void @f(ptr %p) {\nentry:\n  cmpxchg ptr %p, [0 x i8] zeroinitializer, [0 x i8] zeroinitializer seq_cst seq_cst\n  ret void\n}\n";
        let error = parse_module(source).expect_err("zero atomic alignment must fail");
        assert!(error.message.contains("alignment"), "{error:?}");
    }

    #[test]
    fn lexes_attribute_groups() {
        let tokens = Lexer::new("attributes #0 = { nounwind }\n")
            .tokenize()
            .expect("lex");
        assert_eq!(
            tokens[0].kind,
            TokenKind::Ident(Cow::Borrowed("attributes"))
        );
        assert_eq!(tokens[1].kind, TokenKind::AttrGroup(0));
    }

    #[test]
    fn canonicalizes_splat_constants() {
        let source = r#"
@f0 = global <4 x i32> splat (i32 0)
@f5 = global <4 x i32> splat (i32 5)
@fp = global <4 x i32> splat (i32 poison)
@fu = global <4 x i32> splat (i32 undef)
@fn = global <4 x ptr> splat (ptr null)
@fz = global <4 x ptr> zeroinitializer
@fd = global <4 x double> splat (double 0.0)

define <vscale x 4 x i32> @s0() {
  ret <vscale x 4 x i32> splat (i32 0)
}

define <vscale x 4 x i32> @s5() {
  ret <vscale x 4 x i32> splat (i32 5)
}

define <vscale x 4 x i32> @sp() {
  ret <vscale x 4 x i32> splat (i32 poison)
}
"#;
        let module = parse_module(source).expect("parse splats");
        let text = print_module(&module);
        assert!(
            text.contains("@f0 = global <4 x i32> zeroinitializer"),
            "{text}"
        );
        assert!(
            text.contains("@f5 = global <4 x i32> splat (i32 5)"),
            "{text}"
        );
        assert!(text.contains("@fp = global <4 x i32> poison"), "{text}");
        assert!(text.contains("@fu = global <4 x i32> undef"), "{text}");
        assert!(
            text.contains("@fn = global <4 x ptr> splat (ptr null)"),
            "{text}"
        );
        assert!(
            text.contains("@fz = global <4 x ptr> splat (ptr null)"),
            "{text}"
        );
        assert!(
            text.contains("@fd = global <4 x double> zeroinitializer"),
            "{text}"
        );
        assert!(
            text.contains("ret <vscale x 4 x i32> zeroinitializer"),
            "{text}"
        );
        assert!(
            text.contains("ret <vscale x 4 x i32> splat (i32 5)"),
            "{text}"
        );
        assert!(text.contains("ret <vscale x 4 x i32> poison"), "{text}");
    }

    #[test]
    fn accepts_scalable_shufflevector() {
        let source = r#"
define <vscale x 8 x i32> @widen(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 8 x i32> zeroinitializer
  ret <vscale x 8 x i32> %r
}
"#;
        let module = parse_module(source).expect("parse scalable shuffle");
        assert!(verify_module(&module).is_ok());
        assert!(print_module(&module).contains(
            "shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 8 x i32> zeroinitializer"
        ));

        let mixed = r#"
define <vscale x 4 x i32> @bad(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <4 x i32> zeroinitializer
  ret <vscale x 4 x i32> %r
}
"#;
        let error = parse_module(mixed).expect_err("mixed scalability must fail");
        assert_eq!(error.message, "invalid shufflevector operands");
    }

    #[test]
    fn renames_legacy_vector_intrinsics() {
        let source = r#"
declare <4 x i8> @llvm.experimental.vector.extract.v4i8.nxv16i8(<vscale x 16 x i8>, i64)
declare <vscale x 16 x i8> @llvm.experimental.vector.insert.nxv16i8.v4i8(<vscale x 16 x i8>, <4 x i8>, i64)

define <4 x i8> @extract(<vscale x 16 x i8> %a) {
entry:
  %r = call <4 x i8> @llvm.experimental.vector.extract.v4i8.nxv16i8(<vscale x 16 x i8> %a, i64 0)
  ret <4 x i8> %r
}
"#;
        let module = parse_module(source).expect("parse legacy vector intrinsics");
        let printed = print_module(&module);
        assert!(printed.contains("@llvm.vector.extract.v4i8.nxv16i8"));
        assert!(printed.contains("@llvm.vector.insert.nxv16i8.v4i8"));
        assert!(!printed.contains("experimental.vector"));
    }

    #[test]
    fn accepts_nonzero_address_spaces() {
        let module = parse_module("@g = addrspace(1) global i32 0\n").expect("parse global");
        assert_eq!(module.globals.iter().next().unwrap().1.addrspace, 1);
        let source = "define ptr addrspace(1) @f(ptr addrspace(1) %p) {\nentry:\n  ret ptr addrspace(1) %p\n}\n";
        parse_module(source).expect("parse function");
    }

    #[test]
    fn forward_references_do_not_consume_definition_slots() {
        let source = r#"
@x = global ptr @1
@"" = global i32 11
@1 = global i32 22
@"" = global i32 33
@q = global ptr @2
"#;
        let module = parse_module(source).expect("parse");
        let q = module
            .globals
            .iter()
            .find_map(|(_, global)| (module.name(global.name) == "q").then_some(global))
            .expect("q global");
        let ConstKind::Global(target) = module.constant(q.init.expect("q initializer")).kind else {
            panic!("q should reference a global");
        };
        let target = &module.globals[target];
        let value = module.constant(target.init.expect("target initializer"));
        assert_eq!(value.kind, ConstKind::Int(33));
        assert!(print_module(&module).contains("@q = global ptr @2"));
    }

    #[test]
    fn rejects_reused_and_exhausted_numbered_slots() {
        let reused = parse_module("@0 = global i32 1\n@0 = global i32 2\n")
            .expect_err("reused slot must fail");
        assert!(
            reused
                .to_string()
                .contains("expected to be numbered '@1' or greater"),
            "{reused}"
        );

        let exhausted = parse_module(
            "@4294967294 = global i32 0\n@\"\" = global i32 1\n@\"\" = global i32 2\n",
        )
        .expect_err("exhausted slot space must fail");
        assert!(
            exhausted.to_string().contains("too many unnamed globals"),
            "{exhausted}"
        );

        let empty_reference =
            parse_module("@x = global ptr @\"\"\n").expect_err("empty reference must fail");
        assert!(
            empty_reference.to_string().contains("undefined value '@'"),
            "{empty_reference}"
        );
    }

    #[test]
    fn parses_quoted_type_attributes() {
        let source = r#"
%"a b" = type { i64 }
%ab = type { i8 }

declare void @take(ptr byval(%"a b"), ptr byval([8 x i8]))
declare void @other(ptr byval(%ab))
declare void @aligned() #0

attributes #0 = { memory(none) alignstack=16 }
"#;
        let module = parse_module(source).expect("parse");
        assert!(verify_module(&module).is_ok());
        let printed = print_module(&module);
        assert!(printed.contains(r#"byval(%"a b")"#));
        assert!(printed.contains("byval([8 x i8])"));
        assert!(printed.contains("byval(%ab)"));
        assert!(printed.contains("attributes #0 = { memory(none) alignstack=16 }"));
        assert!(printed.contains("; Function Attrs: memory(none) alignstack(16)"));
    }

    #[test]
    fn resolves_forward_global_reference() {
        let source = r#"
@g = global ptr @later
@later = global i32 7
"#;
        let module = parse_module(source).expect("parse");
        assert!(verify_module(&module).is_ok());
        let printed = print_module(&module);
        assert!(printed.contains("@g = global ptr @later"));
        assert!(printed.contains("@later = global i32 7"));
    }

    #[test]
    fn resolves_forward_function_operand() {
        let source = r#"
define ptr @ret_fn() {
entry:
  ret ptr @f
}

define void @f() {
entry:
  ret void
}
"#;
        let module = parse_module(source).expect("parse");
        assert!(verify_module(&module).is_ok());
        let printed = print_module(&module);
        assert!(printed.contains("ret ptr @f"), "{printed}");
    }

    #[test]
    fn resolves_forward_local_in_call_argument() {
        let source = r#"
declare void @g(i32)

define void @f() {
entry:
  br label %def
use:
  call void @g(i32 %x)
  ret void
def:
  %x = add i32 1, 2
  br label %use
}
"#;
        let module = parse_module(source).expect("parse forward call argument");
        assert!(verify_module(&module).is_ok());
        let printed = print_module(&module);
        assert!(printed.contains("call void @g(i32 %x)"), "{printed}");
        assert!(printed.contains("%x = add i32 1, 2"), "{printed}");
        parse_module(&printed).expect("reparse forward call argument");
    }

    #[test]
    fn dso_initializer_uses_function_address_space() {
        let define = "define void @f() addrspace(1) {\n  ret void\n}\n";
        let global = "@d = global ptr addrspace(1) dso_local_equivalent @f\n";
        let module = parse_module(&format!("{define}{global}")).expect("parse dso initializer");
        assert!(verify_module(&module).is_ok());
        let d = module
            .globals
            .iter()
            .find_map(|(_, global)| (module.name(global.name) == "d").then_some(global))
            .expect("d global");
        let init = module.constant(d.init.expect("d initializer"));
        assert!(matches!(module.types.get(init.ty), Type::Pointer(1)));
        let ConstKind::Expr(ConstExpr::DsoLocalEquivalent { value }) = init.kind else {
            panic!("d should use dso_local_equivalent");
        };
        assert!(matches!(module.types.get(value.ty), Type::Pointer(1)));
        assert!(print_module(&module).contains(global));

        // C++ takes a function that comes later for one of address space 0.
        let error = parse_module(&format!("{global}{define}")).expect_err("a later function");
        assert_eq!(
            error.message,
            "constant expression type mismatch: got type 'ptr' but expected 'ptr addrspace(1)'"
        );
        // divergence D-0031: C++ fails an assertion here.
        let global = "@d = global ptr dso_local_equivalent @f\n";
        let error = parse_module(&format!("{global}{define}")).expect_err("a later function");
        assert_eq!(
            error.message,
            "constant expression type mismatch: got type 'ptr addrspace(1)' but expected 'ptr'"
        );
    }

    #[test]
    fn preserves_group_align_and_raw_attribute_bytes() {
        let source = r#"
attributes #0 = { align=16 "key"="\FF" }

declare void @f() #0
"#;
        let module = parse_module(source).expect("parse");
        let printed = print_module(&module);
        assert!(printed.contains("align 16"), "{printed}");
        assert!(printed.contains(r#""key"="\FF""#), "{printed}");
    }

    #[test]
    fn parses_addressed_call_return_attributes() {
        let source = r#"
declare i32 @g() addrspace(1)

define void @f() {
entry:
  %v = call zeroext addrspace(1) i32 @g()
  ret void
}
"#;
        let module = parse_module(source).expect("parse addressed call");
        let printed = print_module(&module);
        assert!(
            printed.contains("call zeroext addrspace(1) i32 @g()"),
            "{printed}"
        );
        parse_module(&printed).expect("reparse addressed call");
    }

    #[test]
    fn forward_pointer_and_call_share_function_address_space() {
        let source = r#"
define void @caller(ptr addrspace(1) %slot) {
entry:
  store ptr addrspace(1) @g, ptr addrspace(1) %slot
  call addrspace(1) void @g()
  ret void
}

define void @g() addrspace(1) {
entry:
  ret void
}
"#;
        let module = parse_module(source).expect("parse shared forward function");
        let printed = print_module(&module);
        assert!(printed.contains("call addrspace(1) void @g()"), "{printed}");
        parse_module(&printed).expect("reparse shared forward function");
    }

    #[test]
    fn nonzero_alias_address_space_survives_print() {
        let source = r#"
target datalayout = "P1"

define void @f() addrspace(1) {
entry:
  ret void
}

@a = alias void (), ptr addrspace(1) @f

define void @caller() {
entry:
  call addrspace(1) void @a()
  call addrspace(1) void dso_local_equivalent @a()
  ret void
}
"#;
        let module = parse_module(source).expect("parse nonzero alias address space");
        let printed = print_module(&module);
        assert!(printed.contains("call addrspace(1) void @a()"), "{printed}");
        assert!(
            printed.contains("call addrspace(1) void dso_local_equivalent @a()"),
            "{printed}"
        );
        assert!(
            !printed.contains("call addrspace(0) void @a()"),
            "{printed}"
        );
        parse_module(&printed).expect("reparse nonzero alias address space");
    }

    #[test]
    fn rejects_implicit_call_address_space_mismatch() {
        let source = r#"
target datalayout = "P1"

declare void @g() addrspace(0)

define void @caller() {
entry:
  call void @g()
  ret void
}
"#;
        let error = parse_module(source).expect_err("implicit call address space mismatch");
        assert_eq!(
            error.message,
            "'@g' defined with type 'ptr' but expected 'ptr addrspace(1)'"
        );
    }

    #[test]
    fn rejects_implicit_indirect_call_address_space_mismatch() {
        let source = r#"
target datalayout = "P1"

define void @caller(ptr %fp) {
entry:
  call void %fp()
  ret void
}
"#;
        let error =
            parse_module(source).expect_err("implicit indirect call address space mismatch");
        assert_eq!(
            error.message,
            "'%fp' defined with type 'ptr' but expected 'ptr addrspace(1)'"
        );

        let valid = source.replace("ptr %fp", "ptr addrspace(1) %fp");
        parse_module(&valid).expect("matching indirect call address space");
    }

    #[test]
    fn accepts_inline_asm_call_under_program_address_space() {
        let source = r#"
target datalayout = "P1"

define void @caller() {
entry:
  call void asm sideeffect "nop", ""()
  call addrspace(1) void asm sideeffect "nop", ""()
  ret void
}
"#;
        let module = parse_module(source).expect("parse inline asm call");
        let printed = print_module(&module);
        parse_module(&printed).expect("reparse inline asm call");
    }

    #[test]
    fn rejects_forward_indirect_call_address_space_mismatch() {
        let source = r#"
target datalayout = "P1"

define void @caller() {
entry:
  br label %def
call:
  call void %fp()
  ret void
def:
  %fp = load ptr, ptr null
  br label %call
}
"#;
        let error = parse_module(source).expect_err("forward indirect call address space mismatch");
        assert!(error.message.contains("type"), "{error:?}");

        let valid = source.replace(
            "%fp = load ptr, ptr null",
            "%fp = load ptr addrspace(1), ptr null",
        );
        let module = parse_module(&valid).expect("matching forward indirect call address space");
        verify_module(&module).expect("verify matching forward indirect call");
    }

    #[test]
    fn rejects_nonpointer_forward_callee() {
        let source = r#"
define void @caller() {
entry:
  br label %def
call:
  call void %fp()
  ret void
def:
  %fp = load i32, ptr null
  br label %call
}
"#;
        let error = parse_module(source).expect_err("non-pointer forward callee");
        assert!(error.message.contains("type"), "{error:?}");
    }

    #[test]
    fn callbr_program_address_space_round_trips() {
        let source = r#"
target datalayout = "P1"

define void @jump() {
entry:
  callbr void asm sideeffect "nop", "!i"()
          to label %fallthrough [label %indirect]
fallthrough:
  ret void
indirect:
  ret void
}
"#;
        let module = parse_module(source).expect("parse callbr under P1");
        let printed = print_module(&module);
        assert!(!printed.contains("callbr addrspace"), "{printed}");
        parse_module(&printed).expect("reparse callbr under P1");
    }

    #[test]
    fn rejects_callbr_address_space_modifier() {
        let source = r#"
define void @jump() {
entry:
  callbr addrspace(1) void asm sideeffect "nop", ""()
          to label %fallthrough [label %indirect]
fallthrough:
  ret void
indirect:
  ret void
}
"#;
        let error = parse_module(source).expect_err("callbr address space modifier");
        assert!(error.message.contains("callbr"), "{error:?}");
    }

    #[test]
    fn rejects_untyped_boolean_alias_target_without_panicking() {
        for source in [
            "@a = alias i1, true",
            "@a = alias i1, false",
            "@a = ifunc i1, true",
            "@a = ifunc i1, false",
        ] {
            // LLParser::parseAliasOrIFunc: "expected type".
            let error = parse_module(source).expect_err("untyped boolean target");
            assert_eq!(error.message, "expected type", "{error:?}");
        }
    }

    #[test]
    fn rejects_untyped_alias_target() {
        let error = parse_module("@a = alias i32, null").expect_err("untyped alias target");
        assert_eq!(error.message, "expected type", "{error:?}");
        let error = parse_module("@a = alias i32, i32 0").expect_err("integer alias target");
        assert!(error.message.contains("pointer type"), "{error:?}");
    }

    #[test]
    fn uses_last_program_address_space_entry() {
        let source = r#"
target datalayout = "P1-P0"

define void @f() {
entry:
  ret void
}

define void @g() addrspace(1) {
entry:
  ret void
}
"#;
        let mut module = parse_module(source).expect("parse reversed program address space");
        let f_name = module.intern("f");
        let g_name = module.intern("g");
        assert_eq!(
            module.functions[module.function_named(f_name).unwrap()].addrspace,
            0
        );
        assert_eq!(
            module.functions[module.function_named(g_name).unwrap()].addrspace,
            1
        );
        let printed = print_module(&module);
        assert!(printed.contains("define void @f() {"), "{printed}");
        assert!(
            printed.contains("define void @g() addrspace(1)"),
            "{printed}"
        );
        parse_module(&printed).expect("reparse reversed program address space");
    }

    #[test]
    fn rejects_mismatched_call_address_space() {
        let source = r#"
declare i32 @g()

define void @f() {
entry:
  %v = call zeroext addrspace(1) i32 @g()
  ret void
}
"#;
        let error = parse_module(source).expect_err("mismatched call address space");
        assert_eq!(
            error.message,
            "'@g' defined with type 'ptr' but expected 'ptr addrspace(1)'"
        );
    }

    #[test]
    fn checks_forward_call_address_space_after_resolution() {
        let valid = r#"
define void @caller() {
entry:
  call addrspace(1) void @f()
  ret void
}

define void @f() addrspace(1) {
entry:
  ret void
}
"#;
        parse_module(valid).expect("matching forward call address space");
        let invalid = valid.replace("define void @f() addrspace(1)", "define void @f()");
        let error = parse_module(&invalid).expect_err("mismatched forward call address space");
        assert_eq!(
            error.message,
            "invalid forward reference to function 'f' with wrong type: \
             expected 'ptr' but was 'ptr addrspace(1)'"
        );
    }

    #[test]
    fn applies_program_address_space_to_functions() {
        let source = r#"
target datalayout = "P1"

define void @f() {
entry:
  ret void
}

define void @g() addrspace(0) {
entry:
  ret void
}
"#;
        let mut module = parse_module(source).expect("parse program address space");
        let f_name = module.intern("f");
        let g_name = module.intern("g");
        let f = module.function_named(f_name).expect("f");
        let g = module.function_named(g_name).expect("g");
        assert_eq!(module.functions[f].addrspace, 1);
        assert_eq!(module.functions[g].addrspace, 0);
        let printed = print_module(&module);
        assert!(
            printed.contains("define void @f() addrspace(1)"),
            "{printed}"
        );
        assert!(
            printed.contains("define void @g() addrspace(0)"),
            "{printed}"
        );
        parse_module(&printed).expect("reparse program address space");
    }

    #[test]
    fn forward_calls_bind_to_aliases() {
        let source = r#"
define void @caller() {
entry:
  call void @a()
  ret void
}

@a = alias void (), ptr @g

define void @g() {
entry:
  ret void
}

define void @later_caller() {
entry:
  call void @a()
  ret void
}
"#;
        let module = parse_module(source).expect("parse forward alias call");
        let printed = print_module(&module);
        assert!(printed.contains("@a = alias void (), ptr @g"), "{printed}");
        assert!(printed.contains("call void @a()"), "{printed}");
        assert!(!printed.contains("declare void @a()"), "{printed}");
        assert_eq!(printed.matches("call void @a()").count(), 2, "{printed}");
        parse_module(&printed).expect("reparse forward alias call");
    }

    #[test]
    fn forward_calls_bind_to_ifuncs() {
        let source = r#"
define void @caller() {
entry:
  call void @foo()
  ret void
}

@foo = ifunc void (), ptr @resolver

define ptr @resolver() {
entry:
  ret ptr @foo
}
"#;
        let module = parse_module(source).expect("parse forward ifunc call");
        let printed = print_module(&module);
        assert!(
            printed.contains("@foo = ifunc void (), ptr @resolver"),
            "{printed}"
        );
        assert!(printed.contains("call void @foo()"), "{printed}");
        assert!(!printed.contains("declare void @foo()"), "{printed}");
        parse_module(&printed).expect("reparse forward ifunc call");
    }

    #[test]
    fn forward_prefix_and_prologue_bind_to_functions() {
        let source = r#"
define void @f() prefix ptr @later prologue ptr @later {
entry:
  ret void
}

define void @later() {
entry:
  ret void
}
"#;
        let module = parse_module(source).expect("parse forward prefix");
        let printed = print_module(&module);
        assert!(printed.contains("prefix ptr @later"), "{printed}");
        assert!(printed.contains("prologue ptr @later"), "{printed}");
        parse_module(&printed).expect("reparse forward prefix");
    }

    #[test]
    fn quoted_alignment_text_is_not_extracted() {
        let source = r#"
attributes #0 = { "custom"="keep align 16 here" align=16 }

define void @f() #0 {
entry:
  ret void
}
"#;
        let module = parse_module(source).expect("parse");
        let printed = print_module(&module);
        assert!(
            printed.contains(r#""custom"="keep align 16 here""#),
            "{printed}"
        );
        let id = module.ordered_functions()[0];
        assert_eq!(module.functions[id].align(), Some(16));
        let reparsed = parse_module(&printed).expect("reparse");
        assert_eq!(print_module(&reparsed), printed);
    }

    #[test]
    fn ppc_special_text_matches_oracle() {
        let source = r#"
@q = global ppc_fp128 +qnan
@n = global ppc_fp128 +nan(0x1)
@s = global ppc_fp128 +snan(0x1)
@i = global ppc_fp128 -inf
"#;
        let module = parse_module(source).expect("parse ppc specials");
        let printed = print_module(&module);
        assert!(printed.contains("@q = global ppc_fp128 +qnan"), "{printed}");
        assert!(printed.contains("@n = global ppc_fp128 +qnan"), "{printed}");
        assert!(printed.contains("@s = global ppc_fp128 +qnan"), "{printed}");
        assert!(printed.contains("@i = global ppc_fp128 -inf"), "{printed}");
    }

    #[test]
    fn decimal_float_overflow_and_underflow_match_llvm() {
        for source in [
            "@x = global half 1.0e-20",
            "@x = global bfloat 1.0e-50",
            "@x = global half 2.9802322387695312e-8",
            "@x = global half 65520.0",
            "@x = global float 3.4028236e38",
            "@x = global fp128 1.0e-4967",
            "@x = global fp128 1.0e4933",
            "@x = global x86_fp80 1.1897314953572318e4932",
            "@x = global ppc_fp128 1.0e309",
        ] {
            parse_module(source).expect_err("decimal constant must not overflow or underflow");
        }
        for source in [
            "@x = global half 2.99e-8",
            "@x = global fp128 6.5e-4966",
            "@x = global fp128 1.0e4932",
        ] {
            parse_module(source).expect("decimal constant is representable");
        }
    }

    #[test]
    fn rounds_half_and_bfloat_literals() {
        let source = r#"
@below_h = global half 1.0014648437499998
@mid_h = global half 1.00146484375
@above_h = global half 1.0014648437500002
@below_b = global bfloat 1.0039062499999998
@mid_b = global bfloat 1.00390625
@above_b = global bfloat 1.0039062500000002
"#;
        let module = parse_module(source).expect("parse");
        let printed = print_module(&module);
        assert!(
            printed.contains("@below_h = global half 1.000980e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@mid_h = global half 1.001950e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@above_h = global half 1.001950e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@below_b = global bfloat 1.000000e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@mid_b = global bfloat 1.000000e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@above_b = global bfloat 1.007810e+00"),
            "{printed}"
        );
    }

    #[test]
    fn accepts_self_and_forward_local_references() {
        let source = r#"
define void @self() {
entry:
  %x = add i32 %x, 1
  ret void
}

define void @forward() {
entry:
  %p = getelementptr i32, ptr null, i32 %n
  %n = load i32, ptr %p
  ret void
}
"#;
        let module = parse_module(source).expect("parse");
        assert!(verify_module(&module).is_ok());
    }

    #[test]
    fn parses_switch_cases() {
        let source = r#"
define i32 @g(i32 %x) {
entry:
  switch i32 %x, label %d [ i32 0, label %a i32 1, label %b ]
a:
  ret i32 1
b:
  ret i32 2
d:
  ret i32 3
}
"#;
        let module = parse_module(source).expect("parse");
        assert!(verify_module(&module).is_ok());
        let printed = print_module(&module);
        assert!(
            printed.contains(
                "switch i32 %x, label %d [\n    i32 0, label %a\n    i32 1, label %b\n  ]"
            )
        );
    }

    #[test]
    fn separates_numbered_and_quoted_locals() {
        let cases = [
            r#"
define i32 @f(i32 %0, i32 %"0") {
entry:
  %1 = add i32 %0, %"0"
  ret i32 %1
}
"#,
            r#"
define i32 @f(i32 %65536, i32 %"65536") {
entry:
  %65537 = add i32 %65536, %"65536"
  ret i32 %65537
}
"#,
        ];
        for source in cases {
            let module = parse_module(source).expect("parse numbered and quoted locals");
            assert!(verify_module(&module).is_ok());
            let id = module.ordered_functions()[0];
            let function = &module.functions[id];
            assert_eq!(function.param_count(), 2);
            let block = function.blocks.iter().next().expect("entry block").1;
            let inst = function.insts.get(block.insts[0]);
            match &inst.kind {
                InstKind::Binary { lhs, rhs, .. } => {
                    assert_eq!(lhs.kind(), OperandKind::Local(0));
                    assert_eq!(rhs.kind(), OperandKind::Local(1));
                }
                other => panic!("unexpected instruction: {other:?}"),
            }
        }
    }

    #[test]
    fn keeps_quoted_numeric_names_distinct_across_round_trip() {
        let source = r#"
define i32 @f(i32 %"+0", i32 %"+00") {
entry:
  ret i32 %"+0"
}
"#;
        let module = parse_module(source).expect("parse quoted numeric parameters");
        assert!(verify_module(&module).is_ok());
        let id = module.ordered_functions()[0];
        let function = &module.functions[id];
        let first = function.local_name(0).expect("first parameter name");
        let second = function.local_name(1).expect("second parameter name");
        assert_ne!(first, second);
        assert_eq!(module.name(first), "+0");
        assert_eq!(module.name(second), "+00");
        let block = function.blocks.iter().next().expect("entry block").1;
        match &function.insts.get(block.insts[0]).kind {
            InstKind::Ret { value: Some(value) } => assert_eq!(value.kind(), OperandKind::Local(0)),
            other => panic!("unexpected terminator: {other:?}"),
        }

        let printed = print_module(&module);
        assert!(printed.contains("%\"+0\""));
        assert!(printed.contains("%\"+00\""));
        let reparsed = parse_module(&printed).expect("reparse printed module");
        let id = reparsed.ordered_functions()[0];
        let function = &reparsed.functions[id];
        let block = function.blocks.iter().next().expect("entry block").1;
        match &function.insts.get(block.insts[0]).kind {
            InstKind::Ret { value: Some(value) } => assert_eq!(value.kind(), OperandKind::Local(0)),
            other => panic!("unexpected reparsed terminator: {other:?}"),
        }
    }
    #[test]
    fn keeps_quoted_digit_names_distinct_from_numbered_slots() {
        let source = r#"
define i32 @f(i32 %0, i32 %"0") {
entry:
  ret i32 %"0"
}
"#;
        let module = parse_module(source).expect("parse quoted digit parameter");
        let id = module.ordered_functions()[0];
        let function = &module.functions[id];
        let slot = function.local_name(0).expect("numbered parameter");
        let quoted = function.local_name(1).expect("quoted parameter");
        assert_ne!(slot, quoted);
        assert_eq!(module.name(slot), "\u{1}0");
        assert_eq!(module.name(quoted), "0");
        assert!(function.local_name_is_slot(0));
        assert!(!function.local_name_is_slot(1));

        let printed = print_module(&module);
        assert!(printed.contains("i32 %0, i32 %\"0\""), "{printed}");
        assert!(printed.contains("ret i32 %\"0\""), "{printed}");
        let reparsed = parse_module(&printed).expect("reparse printed module");
        let id = reparsed.ordered_functions()[0];
        let function = &reparsed.functions[id];
        assert_ne!(
            function.local_name(0).expect("numbered parameter"),
            function.local_name(1).expect("quoted parameter")
        );
        assert!(function.local_name_is_slot(0));
        assert!(!function.local_name_is_slot(1));
    }

    #[test]
    fn keeps_control_prefixed_quoted_name_distinct_from_slot() {
        let source = r#"
define i32 @f(i32 %0, i32 %"\010") {
entry:
  ret i32 %0
}
"#;
        let module = parse_module(source).expect("parse control-prefixed parameter");
        let id = module.ordered_functions()[0];
        let function = &module.functions[id];
        assert!(function.local_name_is_slot(0));
        assert!(!function.local_name_is_slot(1));

        let printed = print_module(&module);
        assert!(printed.contains(r#"i32 %0, i32 %"\010""#), "{printed}");
        let reparsed = parse_module(&printed).expect("reparse printed module");
        let id = reparsed.ordered_functions()[0];
        let function = &reparsed.functions[id];
        assert!(function.local_name_is_slot(0));
        assert!(!function.local_name_is_slot(1));
    }

    #[test]
    fn debug_enumerator_keeps_positive_wide_literals() {
        let source = r#"
!named = !{!0, !1}
!0 = !DIEnumerator(name: "large", value: 170141183460469231731687303715884105728, isUnsigned: true)
!1 = !DIEnumerator(name: "max", value: 340282366920938463463374607431768211455, isUnsigned: true)
"#;
        let module = parse_module(source).expect("parse unsigned wide enumerators");
        let printed = print_module(&module);
        assert!(
            printed.contains(
                "!DIEnumerator(name: \"large\", value: 170141183460469231731687303715884105728, isUnsigned: true)"
            ),
            "{printed}"
        );
        assert!(
            printed.contains(
                "!DIEnumerator(name: \"max\", value: 340282366920938463463374607431768211455, isUnsigned: true)"
            ),
            "{printed}"
        );
    }

    #[test]
    fn debug_enumerator_accepts_positive_signed_wide_literal() {
        let source = r#"
!named = !{!0}
!0 = !DIEnumerator(name: "large", value: 170141183460469231731687303715884105728)
"#;
        let module = parse_module(source).expect("parse positive 128-bit signed enumerator");
        let printed = print_module(&module);
        assert!(
            printed.contains(
                "!DIEnumerator(name: \"large\", value: 170141183460469231731687303715884105728)"
            ),
            "{printed}"
        );
    }

    #[test]
    fn debug_enumerator_accepts_i128_minimum() {
        let source = r#"
!named = !{!0}
!0 = !DIEnumerator(name: "min", value: -170141183460469231731687303715884105728)
"#;
        let module = parse_module(source).expect("parse i128 minimum enumerator");
        let printed = print_module(&module);
        assert!(
            printed.contains(
                "!DIEnumerator(name: \"min\", value: -170141183460469231731687303715884105728)"
            ),
            "{printed}"
        );
    }

    #[test]
    fn parses_wide_and_hex_float_literals_in_target_format() {
        let source = r#"
@fp128_hex = global fp128 +0x1.0p0
@half_mid = global half +0x1.002p0
@half_above = global half +0x1.0020000000000001p0
"#;
        let module = parse_module(source).expect("parse target-width floats");
        let printed = print_module(&module);
        assert!(
            printed.contains("@fp128_hex = global fp128 1.000000e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@half_mid = global half 1.000000e+00"),
            "{printed}"
        );
        assert!(
            printed.contains("@half_above = global half 1.000980e+00"),
            "{printed}"
        );
    }

    #[test]
    fn rejects_malformed_f0x_widths() {
        for source in [
            "@g = global half f0x13C00",
            "@g = global half f0x1",
            "@g = global float f0x1234567",
        ] {
            parse_module(source).expect_err("f0x width must match the float type");
        }
        let module = parse_module("@g = global half f0x3C00").expect("valid half f0x");
        assert!(print_module(&module).contains("@g = global half 1.000000e+00"));
    }

    #[test]
    fn signaling_nan_payload_clears_the_quiet_bit() {
        let module = parse_module("@g = global float +snan(0x400000)").expect("parse snan");
        let printed = print_module(&module);
        assert!(
            printed.contains("@g = global float +snan(0x200000)"),
            "{printed}"
        );
    }

    #[test]
    fn x87_pseudo_denormals_print_canonically() {
        let source = r#"
@positive = global x86_fp80 f0x00008000000000000000
@negative = global x86_fp80 f0x80008000000000000000
"#;
        let module = parse_module(source).expect("parse x87 pseudo-denormals");
        let printed = print_module(&module);
        assert!(
            printed.contains("@positive = global x86_fp80 f0x00018000000000000000"),
            "{printed}"
        );
        assert!(
            printed.contains("@negative = global x86_fp80 f0x80018000000000000000"),
            "{printed}"
        );
    }

    #[test]
    fn comments_adjacent_to_numbers_lex_separately() {
        let source = "@g = global i32 7/* note */\n@h = global i32 8\n";
        let module = parse_module(source).expect("parse adjacent comment");
        assert_eq!(module.globals.len(), 2);
        parse_module("@g = global i32 7 /* ends at eof */").expect("comment ending at eof");
        let error = parse_module("@g = global i32 7\n/*/\n").expect_err("unterminated comment");
        assert!(error.message.contains("unterminated"), "{error:?}");
    }

    #[test]
    fn rejects_zero_width_integer_and_byte_types() {
        for source in ["@g = global b0 0", "@g = global i0 0"] {
            let error = parse_module(source).expect_err("zero width type");
            assert_eq!(
                error.message,
                "bitwidth for integer or byte type out of range"
            );
        }
    }

    #[test]
    fn atomic_byte_loads_and_stores_verify() {
        let source = r#"
define b8 @load_b8(ptr %p) {
entry:
  %v = load atomic b8, ptr %p monotonic, align 1
  ret b8 %v
}
define void @store_b8(ptr %p, b8 %v) {
entry:
  store atomic b8 %v, ptr %p monotonic, align 1
  ret void
}
define <2 x b8> @load_v2b8(ptr %p) {
entry:
  %v = load atomic <2 x b8>, ptr %p monotonic, align 2
  ret <2 x b8> %v
}
"#;
        let module = parse_module(source).expect("parse atomic bytes");
        verify_module(&module).expect("verify atomic bytes");
    }

    #[test]
    fn atomic_byte_access_widths_match_llvm() {
        let valid = r#"
define <2 x b4> @load_v2b4(ptr %p) {
entry:
  %v = load atomic <2 x b4>, ptr %p monotonic, align 1
  ret <2 x b4> %v
}
"#;
        verify_module(&parse_module(valid).expect("parse 8-bit byte vector"))
            .expect("8-bit atomic");

        for source in [
            r#"
define void @store_b24(ptr %p, b24 %v) {
entry:
  store atomic b24 %v, ptr %p monotonic, align 4
  ret void
}
"#,
            r#"
define <3 x b8> @load_v3b8(ptr %p) {
entry:
  %v = load atomic <3 x b8>, ptr %p monotonic, align 4
  ret <3 x b8> %v
}
"#,
            r#"
define b4 @load_b4(ptr %p) {
entry:
  %v = load atomic b4, ptr %p monotonic, align 1
  ret b4 %v
}
"#,
            r#"
define <3 x b4> @load_v3b4(ptr %p) {
entry:
  %v = load atomic <3 x b4>, ptr %p monotonic, align 2
  ret <3 x b4> %v
}
"#,
        ] {
            let module = parse_module(source).expect("parse non-power-of-two atomic");
            verify_module(&module).expect_err("non-power-of-two atomic must fail");
        }
    }

    #[test]
    fn short_local_keys_mix_suffix_bits() {
        let mut buckets = std::collections::HashSet::new();
        for index in 1..=1000 {
            let key = short_name_key(&format!("add{index}")).expect("short key");
            buckets.insert(key & 2047);
        }
        assert!(buckets.len() > 700, "only {} buckets", buckets.len());
    }

    #[test]
    fn release_callback_reports_consumed_source() {
        let source = "define i32 @f() {\nentry:\n  ret i32 0\n}\n";
        let mut calls = 0;
        let module = parse_module_with_release(source, |_| {
            calls += 1;
        })
        .expect("parse with release callback");
        assert!(calls > 0);
        assert_eq!(module.functions.len(), 1);
    }

    #[test]
    fn global_attributes_form_first_use_groups() {
        let source = r#"
@g1 = global i32 7 "key" = "value" "key2" = "value2"
@g2 = global i32 2, align 4 "key3" = "value3"
@g3 = global i32 2 #0
@g4 = global i32 2, align 4 "key5" = "value5" #0

attributes #0 = { "string" = "value" nobuiltin norecurse }
"#;
        let module = parse_module(source).expect("parse global attributes");
        let groups: Vec<Option<u32>> = module.globals.iter().map(|(_, g)| g.attr_group).collect();
        assert_eq!(groups, [Some(1), Some(2), Some(0), Some(3)]);
        let texts: Vec<&str> = groups
            .iter()
            .map(|group| module.attr_group_text(group.unwrap()).unwrap())
            .collect();
        assert_eq!(
            texts,
            [
                r#""key"="value" "key2"="value2""#,
                r#""key3"="value3""#,
                r#""string"="value" nobuiltin norecurse"#,
                r#"nobuiltin norecurse "key5"="value5" "string"="value""#,
            ]
        );
    }

    #[test]
    fn unsuffixed_minmax_intrinsics_are_mangled() {
        let source = r#"
define i16 @f(i8 %x, i8 %y) {
entry:
  %a = zext i8 %x to i16
  %b = zext i8 %y to i16
  %r = call i16 @llvm.umax(i16 %a, i16 %b)
  ret i16 %r
}
"#;
        let mut module = parse_module(source).expect("parse minmax intrinsic");
        let name = module.intern("llvm.umax.i16");
        assert!(module.function_named(name).is_some());
    }

    /// Parses `source`, expecting an error, and returns the error's message
    /// and the source text from its position on.
    fn error_site(source: &str) -> (String, &str) {
        let error = parse_module(source).expect_err("source must not parse");
        let span = error.span.expect("parse errors carry a span");
        (error.message.clone(), &source[span.start as usize..])
    }

    #[test]
    fn debug_field_errors_point_where_llparser_reports_them() {
        // REQUIRE_FIELD: at the closing parenthesis.
        let (message, at) = error_site("!0 = !DIFile(filename: \"a\")\n");
        assert_eq!(message, "missing required field 'directory'");
        assert!(at.starts_with(")\n"), "{at:?}");

        // An invalid value: at the value.
        let (message, at) = error_site("!0 = !DILocation(line: 1, column: 70000, scope: !1)\n");
        assert_eq!(message, "value for 'column' too large, limit is 65535");
        assert!(at.starts_with("70000"), "{at:?}");

        // An invalid flag: at the flag, not at the field.
        let (message, at) =
            error_site("!0 = !DIBasicType(name: \"x\", flags: DIFlagPublic | DIFlagNope)\n");
        assert_eq!(message, "invalid debug info flag 'DIFlagNope'");
        assert!(at.starts_with("DIFlagNope)"), "{at:?}");

        // A repeated field: at its second name.
        let (message, at) =
            error_site("!0 = !DIFile(filename: \"a\", filename: \"b\", directory: \"c\")\n");
        assert_eq!(
            message,
            "field 'filename' cannot be specified more than once"
        );
        assert!(at.starts_with("filename: \"b\""), "{at:?}");

        // A check on several fields: at the node keyword.
        let (message, at) = error_site(
            "!0 = distinct !DICompileUnit(language: DW_LANG_C, sourceLanguageName: DW_LNAME_C, file: !DIFile(filename: \"a\", directory: \"b\"))\n",
        );
        assert_eq!(
            message,
            "can only specify one of 'language' and 'sourceLanguageName' on !DICompileUnit"
        );
        assert!(at.starts_with("!DICompileUnit("), "{at:?}");
    }

    #[test]
    fn debug_field_errors_after_a_nested_node_keep_their_position() {
        // The nested !DIFile pushes and pops its own field spans; the outer
        // node's `column` must still map to its own value.
        let (message, at) = error_site(
            "!0 = !DILocation(line: 1, scope: !DIFile(filename: \"a\", directory: \"b\"), column: 70000)\n",
        );
        assert_eq!(message, "value for 'column' too large, limit is 65535");
        assert!(at.starts_with("70000)"), "{at:?}");

        // An error inside the nested node points into it.
        let (message, at) =
            error_site("!0 = !DILocation(line: 1, scope: !DIFile(filename: \"a\"), column: 2)\n");
        assert_eq!(message, "missing required field 'directory'");
        assert!(at.starts_with("), column: 2)"), "{at:?}");
    }

    #[test]
    fn invalid_casts_are_parse_errors_where_llparser_reports_them() {
        // An instruction: at the operand's type.
        let (message, at) =
            error_site("define void @f(ptr %p) {\n  %x = bitcast ptr %p to i32\n  ret void\n}\n");
        assert_eq!(message, "invalid cast opcode for cast from 'ptr' to 'i32'");
        assert!(at.starts_with("ptr %p to i32"), "{at:?}");

        // A constant expression: at its keyword.
        let (message, at) = error_site(
            "@g = global i32 0\n@h = global i32 ptrtoint (<2 x ptr> <ptr @g, ptr @g> to i32)\n",
        );
        assert_eq!(
            message,
            "invalid cast opcode for cast from '<2 x ptr>' to 'i32'"
        );
        assert!(at.starts_with("ptrtoint ("), "{at:?}");

        // A bitcast between a pointer and an integer: only bytes may hold
        // pointer bits.
        let (message, _) =
            error_site("define i64 @f(ptr %p) {\n  %x = bitcast ptr %p to i64\n  ret i64 %x\n}\n");
        assert_eq!(message, "invalid cast opcode for cast from 'ptr' to 'i64'");

        // Valid casts still parse.
        parse_module("define i64 @f(ptr %p) {\n  %x = ptrtoint ptr %p to i64\n  ret i64 %x\n}\n")
            .expect("a valid cast parses");
    }

    #[test]
    fn local_symbols_reject_visibility_and_dll_storage_at_parse_time() {
        // Globals and aliases: at the name.
        let (message, at) = error_site("@g = internal hidden global i32 0\n");
        assert_eq!(
            message,
            "symbol with local linkage must have default visibility"
        );
        assert!(at.starts_with("@g = "), "{at:?}");
        let (message, at) = error_site("@g = private dllexport global i32 0\n");
        assert_eq!(
            message,
            "symbol with local linkage cannot have a DLL storage class"
        );
        assert!(at.starts_with("@g = "), "{at:?}");

        // Functions: at the first token of the header (LinkageLoc).
        let (message, at) = error_site("define internal protected void @f() {\n  ret void\n}\n");
        assert_eq!(
            message,
            "symbol with local linkage must have default visibility"
        );
        assert!(at.starts_with("internal protected"), "{at:?}");

        parse_module("@g = internal global i32 0\n@h = hidden global i32 0\n")
            .expect("default visibility on a local symbol parses");
    }

    #[test]
    fn casts_to_recursive_structs_are_rejected_without_sizing_them() {
        // C++ rejects `%S` as its body is set. The casts after it are still
        // parsed here, and castIsValid must reject the aggregate before
        // sizing it: sizing `%S` used to recurse until the stack ran out.
        let (message, _) = error_site(
            "%S = type <{ %S }>\ndefine void @f() {\n  %x = trunc i32 1 to %S\n  ret void\n}\n",
        );
        assert_eq!(message, "identified structure type 'S' is recursive");
        let (message, _) =
            error_site("%S = type { %S }\n@g = global i32 bitcast (%S zeroinitializer to i32)\n");
        assert_eq!(message, "identified structure type 'S' is recursive");
    }

    #[test]
    fn pointer_byte_bitcasts_parse_and_the_verifier_checks_their_size() {
        // castIsValid accepts a pointer to or from a byte of any width; only
        // the verifier compares sizes, under the module's data layout. (A
        // null pointer would fold to `b32 0`, as in C++, so the constant
        // casts a global.)
        let source = "@g = global b32 bitcast (ptr @g to b32)\n\
                      define b64 @f(ptr %p) {\n  %x = bitcast ptr %p to b64\n  ret b64 %x\n}\n\
                      define b32 @h(ptr %p) {\n  %x = bitcast ptr %p to b32\n  ret b32 %x\n}\n";
        let module = parse_module(source).expect("pointer/byte bitcasts parse");
        let errors = verify_module(&module).expect_err("32-bit bytes do not hold a 64-bit pointer");
        let invalid = errors
            .iter()
            .filter(|error| error.message == "Invalid bitcast")
            .count();
        assert_eq!(invalid, 2, "{errors:?}");

        let source = "target datalayout = \"e-p:32:32\"\n\
                      define b32 @h(ptr %p) {\n  %x = bitcast ptr %p to b32\n  ret b32 %x\n}\n";
        let module = parse_module(source).expect("pointer/byte bitcast parses");
        assert!(verify_module(&module).is_ok());

        // LLParser does not upgrade the data layout, so with a legacy x86-64
        // layout `addrspace(270)` is still 64 bits wide when llvm-as
        // verifies: C++ reports "Invalid bitcast" here too.
        let source = "target datalayout = \"e-m:e-i64:64\"\n\
                      target triple = \"x86_64-unknown-linux-gnu\"\n\
                      define b32 @f(ptr addrspace(270) %p) {\n  \
                      %x = bitcast ptr addrspace(270) %p to b32\n  ret b32 %x\n}\n";
        let module = parse_module(source).expect("pointer/byte bitcast parses");
        let errors = verify_module(&module).expect_err("p270 is 64 bits in this layout");
        assert!(
            errors
                .iter()
                .any(|error| error.message == "Invalid bitcast"),
            "{errors:?}"
        );
    }

    #[test]
    fn bitcast_pairs_fold_only_as_llvm_folds_them() {
        // foldConstantCastPair without a data layout: a pointer that goes
        // through a byte to an integer or another address space keeps both
        // casts, and the module still verifies.
        let source = "@g = global i32 0\n\
                      @x = global i64 bitcast (b64 bitcast (ptr @g to b64) to i64)\n\
                      @y = global ptr addrspace(1) bitcast (b64 bitcast (ptr @g to b64) to ptr addrspace(1))\n\
                      @a = global ptr bitcast (b64 bitcast (ptr @g to b64) to ptr)\n";
        let module = parse_module(source).expect("nested bitcasts parse");
        verify_module(&module).expect("nested bitcasts verify");
        let printed = crate::print_module(&module);
        assert!(
            printed.contains("@x = global i64 bitcast (b64 bitcast (ptr @g to b64) to i64)"),
            "{printed}"
        );
        assert!(
            printed.contains(
                "@y = global ptr addrspace(1) bitcast (b64 bitcast (ptr @g to b64) to ptr addrspace(1))"
            ),
            "{printed}"
        );
        // A pointer round trip through a byte folds back to the pointer.
        assert!(printed.contains("@a = global ptr @g\n"), "{printed}");
        // Case 18 would fold a pointer through a byte into a pointer vector,
        // a cast castIsValid rejects (C++ fails an assertion). The pair
        // stays, so the printed module parses again even unverified:
        // divergence D-0001.
        let source = "@g = global i32 0\n\
                      @x = global <2 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)\n\
                      @y = global <1 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <1 x ptr>)\n";
        let module = parse_module(source).expect("the pairs parse");
        let printed = crate::print_module(&module);
        assert!(
            printed.contains(
                "@x = global <2 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)"
            ),
            "{printed}"
        );
        assert!(
            printed.contains("@y = global <1 x ptr> bitcast (ptr @g to <1 x ptr>)"),
            "{printed}"
        );
        parse_module(&printed).expect("the printed module parses again");
    }

    #[test]
    fn bitcasts_compare_scalability_as_well_as_width() {
        let source = "define <vscale x 4 x b32> @f(<2 x ptr> %p) {\n  \
                      %x = bitcast <2 x ptr> %p to <vscale x 4 x b32>\n  \
                      ret <vscale x 4 x b32> %x\n}\n";
        let module = parse_module(source).expect("the bitcast parses");
        let errors = verify_module(&module).expect_err("128 bits is not 128 x vscale bits");
        assert!(
            errors
                .iter()
                .any(|error| error.message == "Invalid bitcast"),
            "{errors:?}"
        );
    }

    #[test]
    fn huge_numbered_local_does_not_allocate_a_dense_slot_table() {
        let source = "define i32 @f() {\n  %4294967295 = add i32 0, 0\n  ret i32 %4294967295\n}\n";
        let module = parse_module(source).expect("the huge slot parses");
        let printed = print_module(&module);
        assert!(printed.contains("add i32 0, 0"), "{printed}");
    }

    #[test]
    fn unused_numbered_type_is_not_printed() {
        let source = "%0 = type { i32 }\ndefine void @f() {\n  ret void\n}\n";
        let module = parse_module(source).expect("the numbered type parses");
        let printed = print_module(&module);
        assert!(!printed.contains("%0 = type"), "{printed}");
    }

    #[test]
    fn referenced_numbered_type_is_printed() {
        let source = "%0 = type { i32 }\ndefine void @f(%0 %x) {\n  ret void\n}\n";
        let module = parse_module(source).expect("the numbered type parses");
        let printed = print_module(&module);
        assert!(printed.contains("%0 = type { i32 }"), "{printed}");
    }

    #[test]
    fn freeze_operand_type_is_printed_and_reparses() {
        let source =
            "%0 = type { i32 }\ndefine void @f() {\n  %x = freeze %0 poison\n  ret void\n}\n";
        let module = parse_module(source).expect("the freeze parses");
        verify_module(&module).expect("the freeze module verifies");
        let printed = print_module(&module);
        assert!(printed.contains("%0 = type { i32 }"), "{printed}");
        let reparsed = parse_module(&printed).expect("the printed module reparses");
        assert!(
            print_module(&reparsed).contains("%0 = type { i32 }"),
            "the type survives a round trip"
        );
    }

    #[test]
    fn variadic_call_argument_type_is_printed_and_reparses() {
        let source = "%0 = type { i32 }\ndeclare void @g(...)\ndefine void @f() {\n  call void (...) @g(%0 poison)\n  ret void\n}\n";
        let module = parse_module(source).expect("the variadic call parses");
        verify_module(&module).expect("the variadic call module verifies");
        let printed = print_module(&module);
        assert!(printed.contains("%0 = type { i32 }"), "{printed}");
        let reparsed = parse_module(&printed).expect("the printed module reparses");
        assert!(
            print_module(&reparsed).contains("%0 = type { i32 }"),
            "the type survives a round trip"
        );
    }

    #[test]
    fn legacy_arc_use_upgrades_without_other_intrinsics() {
        let source = r#"
declare void @clang.arc.use(ptr)
define void @f(ptr %p) {
  call void @clang.arc.use(ptr %p)
  ret void
}
"#;
        let module = parse_module(source).expect("the ARC call parses");
        verify_module(&module).expect("the upgraded ARC module verifies");
        let printed = print_module(&module);
        assert!(
            printed.contains("declare void @llvm.objc.clang.arc.use(...)"),
            "{printed}"
        );
        assert!(!printed.contains("@clang.arc.use"), "{printed}");
        assert!(
            printed.contains("call void (...) @llvm.objc.clang.arc.use(ptr %p)"),
            "{printed}"
        );
        let intrinsic = module
            .functions
            .iter()
            .find(|(_, function)| module.name(function.name) == "llvm.objc.clang.arc.use")
            .map(|(id, _)| id)
            .expect("the intrinsic declaration is present");
        let (ret, params, varargs) = module.function_type(intrinsic).expect("a function type");
        assert!(matches!(module.types.get(ret), Type::Void));
        assert!(params.is_empty());
        assert!(varargs);
        let mut calls = 0;
        for (_, function) in module.functions.iter() {
            for (_, inst) in function.insts.iter() {
                if let InstKind::Call { data, .. } = &inst.kind
                    && matches!(data.callee.kind(), OperandKind::Function(callee) if callee == intrinsic)
                {
                    calls += 1;
                    assert_eq!(data.fn_ty, module.functions[intrinsic].ty);
                    assert_eq!(data.args.len(), 1);
                }
            }
        }
        assert_eq!(calls, 1);
        parse_module(&printed).expect("the upgraded module reparses");
    }

    #[test]
    fn forward_call_with_a_numbered_type_prints_and_reparses() {
        let source = "%0 = type { i32 }\ndefine void @caller() {\n  call void @later()\n  ret void\n}\ndeclare void @later()\ndefine void @uses_type() {\n  %x = freeze %0 poison\n  ret void\n}\n";
        let module = parse_module(source).expect("the forward call parses");
        let printed = print_module(&module);
        assert!(printed.contains("%0 = type { i32 }"), "{printed}");
        assert!(printed.contains("declare void @later()"), "{printed}");
        parse_module(&printed).expect("the printed forward-call module reparses");
    }

    #[test]
    fn legacy_arc_use_stays_when_a_function_prefix_uses_it() {
        let source = r#"
declare void @clang.arc.use(ptr)
define void @f(ptr %p) prefix ptr @clang.arc.use {
  call void @clang.arc.use(ptr %p)
  ret void
}
"#;
        let module = parse_module(source).expect("the ARC prefix parses");
        verify_module(&module).expect("the partially upgraded ARC module verifies");
        let printed = print_module(&module);
        assert!(printed.contains("prefix ptr @clang.arc.use"), "{printed}");
        assert!(
            printed.contains("declare void @clang.arc.use(ptr)"),
            "{printed}"
        );
        assert!(
            printed.contains("call void (...) @llvm.objc.clang.arc.use(ptr %p)"),
            "{printed}"
        );
        parse_module(&printed).expect("the partially upgraded module reparses");
    }

    #[test]
    fn legacy_arc_use_stays_when_a_non_call_use_remains() {
        let source = r#"
declare void @clang.arc.use(ptr)
@keep = global ptr @clang.arc.use
define void @f(ptr %p) {
  call void @clang.arc.use(ptr %p)
  ret void
}
"#;
        let module = parse_module(source).expect("the ARC call parses");
        verify_module(&module).expect("the partially upgraded ARC module verifies");
        let printed = print_module(&module);
        assert!(
            printed.contains("declare void @clang.arc.use(ptr)"),
            "{printed}"
        );
        assert!(
            printed.contains("declare void @llvm.objc.clang.arc.use(...)"),
            "{printed}"
        );
        assert!(
            printed.contains("call void (...) @llvm.objc.clang.arc.use(ptr %p)"),
            "{printed}"
        );
        parse_module(&printed).expect("the partially upgraded module reparses");
    }

    #[test]
    fn vector_lengths_are_checked_where_llparser_checks_them() {
        let (message, at) = error_site(
            "define void @f(i32 %x) {\n  %r = trunc i32 %x to <0 x i8>\n  ret void\n}\n",
        );
        assert_eq!(message, "zero element vector is illegal");
        assert!(at.starts_with("0 x i8>"), "{at:?}");
        let (message, at) = error_site("define void @f(<4294967297 x i8> %v) {\n  ret void\n}\n");
        assert_eq!(message, "size too large for vector");
        assert!(at.starts_with("4294967297 x"), "{at:?}");
    }
    /// No construct takes a token that is none: wherever it is, the module
    /// does not parse.
    #[test]
    fn an_invalid_token_is_an_error_everywhere() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
        let mut places = 0;
        for entry in std::fs::read_dir(corpus).expect("the corpus") {
            let path = entry.expect("an entry").path();
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            if source.len() > 6000 || parse_module(&source).is_err() {
                continue;
            }
            for token in Lexer::new(&source).tokenize().expect("tokens") {
                let (before, after) = source.split_at(token.span.start as usize);
                let source = format!("{before} ? {after}");
                assert!(
                    parse_module(&source).is_err(),
                    "{}: {before} ?",
                    path.display()
                );
                places += 1;
            }
        }
        assert!(places > 1000, "{places}");
    }
}
