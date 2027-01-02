//! The debug-info checks of C++'s Verifier: each `CheckDI` in
//! llvm/lib/IR/Verifier.cpp. A failed check is a `VerifyDebugInfo` error:
//! `UpgradeDebugInfo` strips the module's debug info for it instead of
//! rejecting the module.
//!
//! C++ checks each metadata node once, when its walk first reaches it, and
//! a failed check ends only the visitor that made it. The walk here keeps
//! C++'s order, so the messages come out in the order C++ prints them:
//! for each function, its attachments, the `!dbg` locations of its
//! instructions against its subprogram, then per instruction its debug
//! records, its location and its other attachments; then global variables,
//! ifuncs, named metadata and the compile units.

use std::borrow::Cow;
use std::collections::VecDeque;

use llvm_rust_support::{ClearForReuse, Error, FastHashMap, FastHashSet};

use crate::constant::ConstKind;
use crate::debug::{self, DebugKind, DebugLocation, DebugRecord, DebugRecordKind};
use crate::function::{BlockId, FuncId, Function};
use crate::inst::{Attribute, InstId, InstKind, MetadataAttachment, metadata_kind_rank};
use crate::module::{GlobalKind, Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::Type;
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, push_dumps};

// DWARF tags (llvm/include/llvm/BinaryFormat/Dwarf.def).
const TAG_ARRAY_TYPE: u32 = 0x01;
const TAG_CLASS_TYPE: u32 = 0x02;
const TAG_ENUMERATION_TYPE: u32 = 0x04;
const TAG_IMPORTED_DECLARATION: u32 = 0x08;
pub(crate) const TAG_MEMBER: u32 = 0x0d;
const TAG_POINTER_TYPE: u32 = 0x0f;
const TAG_REFERENCE_TYPE: u32 = 0x10;
const TAG_STRING_TYPE: u32 = 0x12;
const TAG_STRUCTURE_TYPE: u32 = 0x13;
const TAG_TYPEDEF: u32 = 0x16;
const TAG_UNION_TYPE: u32 = 0x17;
const TAG_VARIANT: u32 = 0x19;
const TAG_INHERITANCE: u32 = 0x1c;
const TAG_PTR_TO_MEMBER_TYPE: u32 = 0x1f;
const TAG_SET_TYPE: u32 = 0x20;
const TAG_SUBRANGE_TYPE: u32 = 0x21;
const TAG_BASE_TYPE: u32 = 0x24;
const TAG_CONST_TYPE: u32 = 0x26;
const TAG_FRIEND: u32 = 0x2a;
const TAG_NAMELIST: u32 = 0x2b;
const TAG_TEMPLATE_VALUE_PARAMETER: u32 = 0x30;
const TAG_VARIANT_PART: u32 = 0x33;
const TAG_VARIABLE: u32 = 0x34;
const TAG_VOLATILE_TYPE: u32 = 0x35;
const TAG_RESTRICT_TYPE: u32 = 0x37;
const TAG_IMPORTED_MODULE: u32 = 0x3a;
const TAG_UNSPECIFIED_TYPE: u32 = 0x3b;
const TAG_RVALUE_REFERENCE_TYPE: u32 = 0x42;
const TAG_TEMPLATE_ALIAS: u32 = 0x43;
const TAG_ATOMIC_TYPE: u32 = 0x47;
const TAG_IMMUTABLE_TYPE: u32 = 0x4b;
const TAG_LLVM_PTRAUTH_TYPE: u32 = 0x4300;
const TAG_GNU_TEMPLATE_TEMPLATE_PARAM: u32 = 0x4106;
const TAG_GNU_TEMPLATE_PARAMETER_PACK: u32 = 0x4107;

// DWARF base type encodings.
const ATE_BOOLEAN: u32 = 0x02;
const ATE_SIGNED: u32 = 0x05;
const ATE_SIGNED_CHAR: u32 = 0x06;
const ATE_UNSIGNED: u32 = 0x07;
const ATE_UNSIGNED_CHAR: u32 = 0x08;
const ATE_SIGNED_FIXED: u32 = debug::DW_ATE_SIGNED_FIXED;
const ATE_UNSIGNED_FIXED: u32 = 0x0e;

// `DINode::DIFlags` (llvm/include/llvm/IR/DebugInfoFlags.def).
const FLAG_BLOCK_BYREF_STRUCT: u32 = 1 << 4;
const FLAG_ARTIFICIAL: u32 = 1 << 6;
const FLAG_VECTOR: u32 = 1 << 11;
const FLAG_STATIC_MEMBER: u32 = 1 << 12;
const FLAG_LVALUE_REFERENCE: u32 = 1 << 13;
const FLAG_RVALUE_REFERENCE: u32 = 1 << 14;
const FLAG_TYPE_PASS_BY_VALUE: u32 = 1 << 22;
const FLAG_TYPE_PASS_BY_REFERENCE: u32 = 1 << 23;
const FLAG_ALL_CALLS_DESCRIBED: u32 = 1 << 29;

/// `DISubprogram::SPFlagDefinition`.
pub(crate) const SP_FLAG_DEFINITION: u32 = 1 << 3;

// DWARF expression operators.
const OP_LLVM_FRAGMENT: u64 = 0x1000;
const OP_LLVM_ENTRY_VALUE: u64 = 0x1003;
const OP_LLVM_ARG: u64 = 0x1005;
const OP_LLVM_TAG_OFFSET: u64 = 0x1002;

/// Runs every debug-info check and appends what fails to `errors`.
/// Returns the compile units, for [`verify_compile_units`].
pub(crate) fn verify_debug_info(module: &Module, errors: &mut Vec<VerifyError>) -> Vec<MetadataId> {
    if module.metadata.is_empty() && module.named_metadata.is_empty() {
        return Vec::new();
    }
    let mut verifier = DebugVerifier::new(module);
    verifier.run();
    errors.append(&mut verifier.errors);
    verifier.compile_units
}

/// `Verifier::verifyCompileUnits`, which comes after all other metadata.
pub(crate) fn verify_compile_units(
    module: &Module,
    units: &[MetadataId],
    errors: &mut Vec<VerifyError>,
) {
    if units.is_empty() {
        return;
    }
    let listed: FastHashSet<MetadataId> = module
        .named_metadata
        .iter()
        .filter(|(name, _)| module.name(*name) == "llvm.dbg.cu")
        .flat_map(|(_, nodes)| nodes.iter().copied())
        .collect();
    for &unit in units {
        if !listed.contains(&unit) {
            let message = "DICompileUnit not listed in llvm.dbg.cu";
            let mut error = Error::verify_debug_info(message);
            push_dumps(&mut error, &[Dump::Metadata(unit)]);
            errors.push(error);
        }
    }
}

/// What a check prints after its message, and in what order: C++'s
/// `CheckDI(Cond, Message, Values...)` writes each non-null value.
type Dumps<const N: usize> = [Option<Dump>; N];

fn md(id: Option<MetadataId>) -> Option<Dump> {
    id.map(Dump::Metadata)
}

fn node(id: MetadataId) -> Option<Dump> {
    Some(Dump::Metadata(id))
}

/// Where a debug record sits: what C++ prints for `BB` and `F`.
#[derive(Clone, Copy)]
struct RecordSite {
    func: FuncId,
    inst: InstId,
    block: BlockId,
    index: u32,
}

impl RecordSite {
    fn record(self) -> Option<Dump> {
        Some(Dump::Record(self.func, self.inst, self.index))
    }

    fn block(self) -> Option<Dump> {
        Some(Dump::Block(self.func, self.block))
    }

    fn function(self) -> Option<Dump> {
        Some(Dump::Function(self.func))
    }
}

/// Up to this length, reading a list again costs less than looking up what
/// it said.
const SHORT: usize = 16;

struct DebugVerifier<'m> {
    module: &'m Module,
    errors: Vec<VerifyError>,
    /// C++ `MDNodes`: the nodes a walk has reached, each visited once.
    visited: Vec<bool>,
    /// C++ `DIScopeChainReachesCycle`, per node: 0 unknown, 1 no cycle,
    /// 2 a cycle.
    reaches_cycle: Vec<u8>,
    /// The `Seen` set of one function's location walk: a node is in it
    /// when its stamp is the current generation.
    seen: Vec<u32>,
    seen_generation: u32,
    /// C++ `CUVisited`, in the order the compile units passed their checks.
    compile_units: Vec<MetadataId>,
    /// C++ `DISubprogramAttachments`.
    subprogram_functions: FastHashMap<MetadataId, FuncId>,
    /// C++ `HasDebugInfo`: set by each function's visit, unless a check of
    /// its attachments ends that visit first.
    has_debug_info: bool,
    /// C++ `DebugFnArgs`, per function: the variable seen for each
    /// argument number.
    function_args: FastHashMap<u32, MetadataId>,
    semantic_interposition: bool,
    /// Whether the module has a debug node or a location at all.
    has_debug_nodes: bool,
    /// The subprogram of each lexical block asked about so far.
    block_subprograms: FastHashMap<MetadataId, Option<MetadataId>>,
    /// The outermost scope of each inlined location asked about so far.
    inlined_at_scopes: FastHashMap<MetadataId, Option<MetadataId>>,
    /// Answers that take a scan of something many records or calls share:
    /// long expressions, long parameter attribute lists (by the address of
    /// the module's list: is `swiftasync` in it?), and callees with many
    /// attachments. Short ones are read again, which costs less.
    expressions: FastHashMap<MetadataId, ExpressionFacts>,
    swiftasync_lists: FastHashMap<*const Attribute, bool>,
    subprograms: FastHashMap<FuncId, Option<MetadataId>>,
    /// The size of each type on a long chain of types without one.
    type_sizes: FastHashMap<MetadataId, Option<u64>>,
    /// Buffers kept between walks.
    queue: VecDeque<MetadataId>,
    operands: Vec<MetadataId>,
    scope_chain: Vec<MetadataId>,
    block_chain: Vec<MetadataId>,
    location_chain: Vec<MetadataId>,
    type_chain: Vec<MetadataId>,
}

impl<'m> DebugVerifier<'m> {
    fn new(module: &'m Module) -> Self {
        Self {
            module,
            errors: Vec::new(),
            visited: vec![false; module.metadata.len()],
            reaches_cycle: vec![0; module.metadata.len()],
            seen: vec![0; module.metadata.len()],
            seen_generation: 0,
            compile_units: Vec::new(),
            subprogram_functions: FastHashMap::default(),
            has_debug_info: false,
            function_args: FastHashMap::default(),
            semantic_interposition: module.semantic_interposition(),
            has_debug_nodes: module
                .metadata
                .values()
                .any(|metadata| matches!(metadata, Metadata::Debug(_) | Metadata::Location { .. })),
            queue: VecDeque::new(),
            operands: Vec::new(),
            scope_chain: Vec::new(),
            block_chain: Vec::new(),
            location_chain: Vec::new(),
            block_subprograms: FastHashMap::default(),
            inlined_at_scopes: FastHashMap::default(),
            expressions: FastHashMap::default(),
            swiftasync_lists: FastHashMap::default(),
            subprograms: FastHashMap::default(),
            type_sizes: FastHashMap::default(),
            type_chain: Vec::new(),
        }
    }

    fn fail<const N: usize>(&mut self, message: &str, dumps: Dumps<N>) {
        let mut error = Error::verify_debug_info(message);
        let dumps: Vec<Dump> = dumps.into_iter().flatten().collect();
        push_dumps(&mut error, &dumps);
        self.errors.push(error);
    }

    /// C++ `BrokenDebugInfo`: whether any check has failed so far.
    fn broken(&self) -> bool {
        !self.errors.is_empty()
    }

    // ---- Metadata classification -------------------------------------

    fn get(&self, id: MetadataId) -> Option<&'m Metadata> {
        match self.module.metadata.try_get(id) {
            Some(Metadata::Placeholder) | None => None,
            Some(metadata) => Some(metadata),
        }
    }

    fn kind(&self, id: MetadataId) -> Option<&'m DebugKind> {
        match self.get(id) {
            Some(Metadata::Debug(node)) => Some(&node.kind),
            _ => None,
        }
    }

    fn location(&self, id: MetadataId) -> Option<&'m DebugLocation> {
        match self.get(id) {
            Some(Metadata::Location { location, .. }) => Some(location),
            _ => None,
        }
    }

    fn is_distinct(&self, id: MetadataId) -> bool {
        match self.get(id) {
            Some(Metadata::Node { distinct, .. } | Metadata::Location { distinct, .. }) => {
                *distinct
            }
            Some(Metadata::Debug(node)) => node.distinct,
            _ => false,
        }
    }

    /// Whether `id` is an `MDNode`: a tuple, a location or a debug node
    /// other than a `DIArgList`.
    fn is_md_node(&self, id: MetadataId) -> bool {
        match self.get(id) {
            Some(Metadata::Node { .. } | Metadata::Location { .. }) => true,
            Some(Metadata::Debug(node)) => !matches!(node.kind, DebugKind::ArgList { .. }),
            _ => false,
        }
    }

    /// An `MDNode` without operands: an empty tuple, an expression (whose
    /// elements are not operands) or an assignment id.
    fn is_empty_node(&self, id: MetadataId) -> bool {
        match self.get(id) {
            Some(Metadata::Node { operands, .. }) => operands.is_empty(),
            Some(Metadata::Debug(node)) => {
                matches!(
                    node.kind,
                    DebugKind::Expression { .. } | DebugKind::AssignId
                )
            }
            _ => false,
        }
    }

    fn is_tuple(&self, id: MetadataId) -> bool {
        matches!(self.get(id), Some(Metadata::Node { .. }))
    }

    fn is_constant(&self, id: MetadataId) -> bool {
        matches!(self.get(id), Some(Metadata::Value { .. }))
    }

    fn is_value(&self, id: MetadataId) -> bool {
        matches!(
            self.get(id),
            Some(Metadata::Value { .. } | Metadata::LocalValue { .. })
        )
    }

    fn is_type(&self, id: MetadataId) -> bool {
        self.kind(id).is_some_and(DebugKind::is_type)
    }

    /// C++ `isType`: null or a `DIType`.
    fn null_or_type(&self, id: Option<MetadataId>) -> bool {
        id.is_none_or(|id| self.is_type(id))
    }

    fn is_scope(&self, id: MetadataId) -> bool {
        self.kind(id).is_some_and(|kind| {
            kind.is_type()
                || matches!(
                    kind,
                    DebugKind::File { .. }
                        | DebugKind::CompileUnit { .. }
                        | DebugKind::Subprogram { .. }
                        | DebugKind::LexicalBlock { .. }
                        | DebugKind::LexicalBlockFile { .. }
                        | DebugKind::Namespace { .. }
                        | DebugKind::Module { .. }
                        | DebugKind::CommonBlock { .. }
                )
        })
    }

    fn is_local_scope(&self, id: MetadataId) -> bool {
        matches!(
            self.kind(id),
            Some(
                DebugKind::Subprogram { .. }
                    | DebugKind::LexicalBlock { .. }
                    | DebugKind::LexicalBlockFile { .. }
            )
        )
    }

    fn is_file(&self, id: MetadataId) -> bool {
        matches!(self.kind(id), Some(DebugKind::File { .. }))
    }

    fn is_subprogram(&self, id: MetadataId) -> bool {
        matches!(self.kind(id), Some(DebugKind::Subprogram { .. }))
    }

    fn is_definition(&self, id: MetadataId) -> bool {
        matches!(
            self.kind(id),
            Some(DebugKind::Subprogram { sp_flags, .. }) if sp_flags & SP_FLAG_DEFINITION != 0
        )
    }

    fn is_variable(&self, id: MetadataId) -> bool {
        matches!(
            self.kind(id),
            Some(DebugKind::LocalVariable { .. } | DebugKind::GlobalVariable { .. })
        )
    }

    fn is_expression(&self, id: MetadataId) -> bool {
        matches!(self.kind(id), Some(DebugKind::Expression { .. }))
    }

    fn is_derived_type(&self, id: MetadataId) -> bool {
        matches!(self.kind(id), Some(DebugKind::DerivedType { .. }))
    }

    /// `isa<DINode>`: every specialized node but expressions, argument
    /// lists, global variable expressions, assignment ids and locations.
    fn is_di_node(&self, id: MetadataId) -> bool {
        self.kind(id).is_some_and(|kind| {
            !matches!(
                kind,
                DebugKind::Expression { .. }
                    | DebugKind::ArgList { .. }
                    | DebugKind::GlobalVariableExpression { .. }
                    | DebugKind::AssignId
            )
        })
    }

    /// A bound of a subrange: a constant, a variable or an expression.
    fn is_bound(&self, id: MetadataId) -> bool {
        self.is_constant(id) || self.is_variable(id) || self.is_expression(id)
    }

    fn string_is_empty(&self, id: Option<MetadataId>) -> bool {
        match id.and_then(|id| self.get(id)) {
            Some(Metadata::String(text)) => text.is_empty(),
            _ => true,
        }
    }

    /// The operands of a tuple, `None` for a null operand.
    fn tuple_operands(
        &self,
        id: MetadataId,
    ) -> impl ExactSizeIterator<Item = Option<MetadataId>> + 'm {
        let operands: &'m [MetadataOperand] = match self.get(id) {
            Some(Metadata::Node { operands, .. }) => operands,
            _ => &[],
        };
        operands.iter().map(|operand| match operand {
            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
            MetadataOperand::Null => None,
        })
    }

    /// A constant integer's value, sign-extended from its width.
    fn constant_signed(&self, id: MetadataId) -> Option<i128> {
        let Some(Metadata::Value { ty, value }) = self.get(id) else {
            return None;
        };
        let ConstKind::Int(bits) = self.module.constant(*value).kind else {
            return None;
        };
        let Type::Int(width) = self.module.types.get(*ty) else {
            return None;
        };
        let width = (*width).clamp(1, 128);
        let shift = 128 - width;
        Some(((bits << shift) as i128) >> shift)
    }

    fn constant_unsigned(&self, id: MetadataId) -> Option<u128> {
        let Some(Metadata::Value { value, .. }) = self.get(id) else {
            return None;
        };
        match self.module.constant(*value).kind {
            ConstKind::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// The DWARF tag of a `DINode`.
    fn tag(&self, id: MetadataId) -> Option<u32> {
        Some(match self.kind(id)? {
            DebugKind::BasicType { tag, .. }
            | DebugKind::StringType { tag, .. }
            | DebugKind::DerivedType { tag, .. }
            | DebugKind::CompositeType { tag, .. }
            | DebugKind::FixedPointType { tag, .. }
            | DebugKind::TemplateValueParameter { tag, .. }
            | DebugKind::ImportedEntity { tag, .. }
            | DebugKind::Generic { tag, .. } => *tag,
            DebugKind::Subrange { .. } | DebugKind::SubrangeType { .. } => TAG_SUBRANGE_TYPE,
            _ => return None,
        })
    }

    /// `getRawDIScopeParent`.
    fn scope_parent(&self, id: MetadataId) -> Option<MetadataId> {
        let kind = self.kind(id)?;
        if kind.is_type() {
            return type_parts(kind).0;
        }
        match kind {
            DebugKind::Subprogram { scope, .. }
            | DebugKind::LexicalBlock { scope, .. }
            | DebugKind::LexicalBlockFile { scope, .. }
            | DebugKind::Namespace { scope, .. }
            | DebugKind::CommonBlock { scope, .. }
            | DebugKind::Module { scope, .. } => *scope,
            _ => None,
        }
    }

    /// `Verifier::hasDIScopeCycle`: whether following scopes from `start`
    /// repeats a node. Every scope on the way remembers the answer.
    fn has_scope_cycle(&mut self, start: Option<MetadataId>) -> bool {
        // Most questions are about a scope already answered.
        if let Some(id) = start {
            match self.reaches_cycle.get(id.index()) {
                Some(1) => return false,
                Some(2) => return true,
                _ => {}
            }
        }
        let mut chain = std::mem::take(&mut self.scope_chain);
        chain.clear();
        // A chain is a handful of scopes: look for a repeat in it, and only
        // switch to a set for a long one.
        let mut long_chain: Option<FastHashSet<MetadataId>> = None;
        let mut current = start;
        let result = loop {
            let Some(scope) = current.filter(|&id| self.is_scope(id)) else {
                break false;
            };
            match self.reaches_cycle.get(scope.index()) {
                Some(1) => break false,
                Some(2) => break true,
                _ => {}
            }
            let repeated = match &mut long_chain {
                Some(seen) => !seen.insert(scope),
                None if chain.len() < 32 => chain.contains(&scope),
                None => {
                    let mut seen: FastHashSet<MetadataId> = chain.iter().copied().collect();
                    let repeated = !seen.insert(scope);
                    long_chain = Some(seen);
                    repeated
                }
            };
            if repeated {
                break true;
            }
            chain.push(scope);
            current = self.scope_parent(scope);
        };
        for &scope in &chain {
            if let Some(cached) = self.reaches_cycle.get_mut(scope.index()) {
                *cached = if result { 2 } else { 1 };
            }
        }
        self.scope_chain = chain;
        result
    }

    /// `Verifier::getSubprogram`: the subprogram a local scope is in, or
    /// `None` for a broken scope chain.
    /// Each block on the way remembers the answer, so nested blocks cost
    /// their depth once, not once per location in them.
    fn subprogram_of(&mut self, scope: Option<MetadataId>) -> Option<MetadataId> {
        if self.has_scope_cycle(scope) {
            return None;
        }
        let start = scope?;
        if self.is_subprogram(start) {
            return Some(start);
        }
        if let Some(&cached) = self.block_subprograms.get(&start) {
            return cached;
        }
        let mut chain = std::mem::take(&mut self.block_chain);
        chain.clear();
        let mut current = scope;
        let result = loop {
            let Some(id) = current else {
                break None;
            };
            if let Some(&cached) = self.block_subprograms.get(&id) {
                break cached;
            }
            match self.kind(id) {
                Some(DebugKind::Subprogram { .. }) => break Some(id),
                Some(
                    DebugKind::LexicalBlock { scope, .. }
                    | DebugKind::LexicalBlockFile { scope, .. },
                ) => {
                    chain.push(id);
                    current = *scope;
                }
                _ => break None,
            }
        };
        for &block in &chain {
            self.block_subprograms.insert(block, result);
        }
        self.block_chain = chain;
        result
    }

    /// `DILocation::getInlinedAtScope`'s raw scope: the scope of the last
    /// location of the inlined-at chain, or `None` when the chain breaks
    /// (an inlined-at that is no location, or a cycle). Every location on
    /// the way remembers the answer.
    fn inlined_at_scope(&mut self, start: MetadataId) -> Option<MetadataId> {
        // Most locations are not inlined: their scope needs no memory.
        let location = self.location(start)?;
        if location.inlined_at.is_none() {
            return location.scope;
        }
        let mut chain = std::mem::take(&mut self.location_chain);
        chain.clear();
        let mut current = start;
        let result = loop {
            if let Some(&cached) = self.inlined_at_scopes.get(&current) {
                break cached;
            }
            let Some(location) = self.location(current) else {
                break None;
            };
            chain.push(current);
            if chain.len() > self.module.metadata.len() {
                break None;
            }
            match location.inlined_at {
                Some(next) => current = next,
                None => break location.scope,
            }
        };
        for &location in &chain {
            self.inlined_at_scopes.insert(location, result);
        }
        self.location_chain = chain;
        result
    }

    /// `DIVariable::getSizeInBits`.
    fn variable_size(&mut self, variable: MetadataId) -> Option<u64> {
        let mut ty = match self.kind(variable)? {
            DebugKind::LocalVariable { ty, .. } | DebugKind::GlobalVariable { ty, .. } => *ty,
            _ => return None,
        };
        // A long chain of types without a size is walked once: every type on
        // it has the size found at its end.
        let mut chain = std::mem::take(&mut self.type_chain);
        chain.clear();
        let size = loop {
            let Some(id) = ty else { break None };
            if let Some(&size) = self.type_sizes.get(&id) {
                break size;
            }
            let Some(kind) = self.kind(id) else {
                break None;
            };
            if kind.is_type() {
                let size = type_size(kind)
                    .and_then(|size| self.constant_unsigned(size))
                    .unwrap_or(0) as u64;
                if size != 0 {
                    break Some(size);
                }
            }
            let DebugKind::DerivedType { base_type, .. } = kind else {
                break None;
            };
            chain.push(id);
            ty = *base_type;
            if chain.len() > self.module.metadata.len() {
                break None;
            }
        };
        if chain.len() > SHORT {
            self.type_sizes.extend(chain.iter().map(|&id| (id, size)));
        }
        self.type_chain = chain;
        size
    }

    // ---- The walk ------------------------------------------------------

    fn run(&mut self) {
        let module = self.module;
        for (func_id, function) in module.functions.iter() {
            if function.is_placeholder {
                continue;
            }
            self.visit_function(func_id, function);
            self.visit_function_body(func_id, function);
            self.function_args.clear_for_reuse();
        }
        for (global_id, global) in module.globals.iter() {
            if global.kind != GlobalKind::Variable {
                continue;
            }
            for attachment in global.metadata() {
                if attachment.kind != "dbg" {
                    continue;
                }
                if matches!(
                    self.kind(attachment.node),
                    Some(DebugKind::GlobalVariableExpression { .. })
                ) {
                    self.visit_global_variable_expression(attachment.node);
                } else {
                    self.fail(
                        "!dbg attachment of global variable must be a DIGlobalVariableExpression",
                        [],
                    );
                    break;
                }
            }
            let _ = global_id;
        }
        for (global_id, global) in module.globals.iter() {
            if global.kind != GlobalKind::IFunc {
                continue;
            }
            for attachment in by_kind(global.metadata()).iter() {
                if attachment.kind == "dbg" {
                    self.fail(
                        "an ifunc may not have a !dbg attachment",
                        [Some(Dump::Global(global_id))],
                    );
                    break;
                }
                self.visit_md_node(attachment.node, false);
            }
        }
        for (index, (name, nodes)) in module.named_metadata.iter().enumerate() {
            let name = module.name(*name);
            let named = Some(Dump::NamedMetadata(index as u32));
            if name.starts_with("llvm.dbg.") && name != "llvm.dbg.cu" {
                self.fail(
                    "unrecognized named metadata node in the llvm.dbg namespace",
                    [named],
                );
                continue;
            }
            for &id in nodes {
                if name == "llvm.dbg.cu"
                    && !matches!(self.kind(id), Some(DebugKind::CompileUnit { .. }))
                {
                    self.fail("invalid compile unit", [named, node(id)]);
                    break;
                }
                if self.is_md_node(id) {
                    self.visit_md_node(id, true);
                }
            }
        }
    }

    /// The subprogram `function` is attached to: C++ `getSubprogram`.
    fn function_subprogram(&self, function: &Function) -> Option<MetadataId> {
        function
            .metadata()
            .iter()
            .find(|attachment| attachment.kind == "dbg")
            .map(|attachment| attachment.node)
            .filter(|&id| self.is_subprogram(id))
    }

    /// `function_subprogram` of a callee, which any number of calls may name.
    fn callee_subprogram(&mut self, id: FuncId, callee: &Function) -> Option<MetadataId> {
        if callee.metadata().len() <= SHORT {
            return self.function_subprogram(callee);
        }
        if let Some(&subprogram) = self.subprograms.get(&id) {
            return subprogram;
        }
        let subprogram = self.function_subprogram(callee);
        self.subprograms.insert(id, subprogram);
        subprogram
    }

    /// The facts of the expression `id`, whose elements are `elements`.
    fn expression_facts(&mut self, id: MetadataId, elements: &[u64]) -> ExpressionFacts {
        if elements.len() <= SHORT {
            return ExpressionFacts::new(elements);
        }
        *self
            .expressions
            .entry(id)
            .or_insert_with(|| ExpressionFacts::new(elements))
    }

    /// Whether parameter `index` of `function` is `swiftasync`.
    fn is_swiftasync(&mut self, function: &Function, index: usize) -> bool {
        let attrs = function.param_attrs(index);
        let scan = || attrs.iter().any(|attr| attr.0.trim() == "swiftasync");
        if attrs.len() <= SHORT {
            return scan();
        }
        *self
            .swiftasync_lists
            .entry(attrs.as_ptr())
            .or_insert_with(scan)
    }

    /// The debug-info half of `Verifier::visitFunction`.
    fn visit_function(&mut self, func_id: FuncId, function: &Function) {
        let function_dump = Some(Dump::Function(func_id));
        let ordered = by_kind(function.metadata());
        if function.is_declaration {
            for attachment in ordered.iter() {
                if attachment.kind == "dbg" && self.is_distinct(attachment.node) {
                    self.fail(
                        "function declaration may only have a unique !dbg attachment",
                        [function_dump],
                    );
                    return;
                }
                if self.is_md_node(attachment.node) {
                    self.visit_md_node(attachment.node, true);
                }
            }
            self.has_debug_info = self.function_subprogram(function).is_some();
            return;
        }
        let mut debug_attachments = 0;
        for attachment in ordered.iter() {
            let mut allow_locations = false;
            if attachment.kind == "dbg" {
                let sp = attachment.node;
                debug_attachments += 1;
                if debug_attachments != 1 {
                    self.fail(
                        "function must have a single !dbg attachment",
                        [function_dump, node(sp)],
                    );
                    return;
                }
                if !self.is_subprogram(sp) {
                    self.fail(
                        "function !dbg attachment must be a subprogram",
                        [function_dump, node(sp)],
                    );
                    return;
                }
                if !self.is_distinct(sp) {
                    self.fail(
                        "function definition may only have a distinct !dbg attachment",
                        [function_dump],
                    );
                    return;
                }
                match self.subprogram_functions.get(&sp) {
                    Some(&other) if other != func_id => {
                        self.fail(
                            "DISubprogram attached to more than one function",
                            [node(sp), function_dump],
                        );
                        return;
                    }
                    _ => {
                        self.subprogram_functions.insert(sp, func_id);
                    }
                }
                allow_locations = true;
            }
            if self.is_md_node(attachment.node) {
                self.visit_md_node(attachment.node, allow_locations);
            }
        }
        let Some(subprogram) = self.function_subprogram(function) else {
            self.has_debug_info = false;
            return;
        };
        self.has_debug_info = true;
        // Every `!dbg` location (and each location of an `llvm.loop`) must
        // lead back to the function's subprogram.
        self.seen_generation = self.seen_generation.wrapping_add(1);
        if self.seen_generation == 0 {
            self.seen.fill(0);
            self.seen_generation = 1;
        }
        for (_, block) in function.blocks_in_order() {
            for &inst in &block.insts {
                let metadata = function.inst_metadata.get(inst);
                if let Some(location) = metadata.debug_loc {
                    self.visit_debug_loc(func_id, inst, subprogram, location);
                }
                for attachment in metadata.metadata {
                    if attachment.kind != "llvm.loop" {
                        continue;
                    }
                    for operand in self.tuple_operands(attachment.node).skip(1).flatten() {
                        self.visit_debug_loc(func_id, inst, subprogram, operand);
                    }
                }
                if self.broken() {
                    return;
                }
            }
        }
    }

    /// `VisitDebugLoc` in `Verifier::visitFunction`.
    fn visit_debug_loc(
        &mut self,
        func_id: FuncId,
        inst: InstId,
        subprogram: MetadataId,
        id: MetadataId,
    ) {
        let Some(location) = self.location(id) else {
            return;
        };
        if !self.insert_seen(id) {
            return;
        }
        let parent = location.scope;
        if !parent.is_some_and(|scope| self.is_local_scope(scope)) {
            self.fail(
                "DILocation's scope must be a DILocalScope",
                [
                    node(subprogram),
                    Some(Dump::Function(func_id)),
                    Some(Dump::Inst(func_id, inst, None)),
                    node(id),
                    md(parent),
                ],
            );
            return;
        }
        let Some(scope) = self
            .inlined_at_scope(id)
            .filter(|&scope| self.is_local_scope(scope))
        else {
            return;
        };
        if !self.insert_seen(scope) {
            return;
        }
        if self.has_scope_cycle(Some(scope)) {
            return;
        }
        let Some(scope_subprogram) = self.subprogram_of(Some(scope)) else {
            return;
        };
        if scope != scope_subprogram && !self.insert_seen(scope_subprogram) {
            return;
        }
        if scope_subprogram != subprogram {
            self.fail(
                "!dbg attachment points at wrong subprogram for function",
                [
                    node(subprogram),
                    Some(Dump::Function(func_id)),
                    Some(Dump::Inst(func_id, inst, None)),
                    node(id),
                    node(scope),
                    node(scope_subprogram),
                ],
            );
        }
    }

    /// The debug-info checks of each instruction, in order.
    fn visit_function_body(&mut self, func_id: FuncId, function: &Function) {
        if function.is_declaration {
            return;
        }
        let module = self.module;
        let function_subprogram = self.function_subprogram(function);
        for (block_id, block) in function.blocks_in_order() {
            for &inst in &block.insts {
                let metadata = function.inst_metadata.get(inst);
                let instruction = &function.insts[inst];
                if !metadata.debug_records.is_empty() {
                    if matches!(instruction.kind, InstKind::Phi { .. }) {
                        self.fail(
                            "PHI Node must not have any attached DbgRecords",
                            [Some(Dump::Inst(func_id, inst, None))],
                        );
                    } else {
                        for (index, record) in metadata.debug_records.iter().enumerate() {
                            let site = RecordSite {
                                func: func_id,
                                inst,
                                block: block_id,
                                index: index as u32,
                            };
                            self.visit_record(site, function, record);
                        }
                    }
                }
                let data = match &instruction.kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => Some(data),
                    _ => None,
                };
                if let Some(data) = data
                    && let OperandKind::Function(callee_id) = data.callee.kind()
                    && let Some(callee) = module.functions.try_get(callee_id)
                {
                    // `visitIntrinsicCall`, for an intrinsic LLVM knows.
                    if data
                        .args
                        .iter()
                        .any(|arg| matches!(arg.kind(), OperandKind::Metadata(_)))
                        && crate::intrinsics::is_known_intrinsic(module.name(callee.name))
                    {
                        for arg in &data.args {
                            if let OperandKind::Metadata(id) = arg.kind()
                                && self.is_md_node(id)
                            {
                                self.visit_md_node(id, false);
                            }
                        }
                    }
                    // `getCalledFunction` is the callee only when the call
                    // has the callee's own type.
                    if function_subprogram.is_some()
                        && callee.ty == data.fn_ty
                        && !module.function_is_interposable(callee, self.semantic_interposition)
                        && !callee.is_declaration
                        && metadata.debug_loc.is_none()
                        && self.callee_subprogram(callee_id, callee).is_some()
                    {
                        self.fail(
                            "inlinable function call in a function with debug info must have a !dbg location",
                            [Some(Dump::Inst(func_id, inst, None))],
                        );
                        // The failure ends `visitCallBase` before it reaches
                        // `visitInstruction`.
                        continue;
                    }
                }
                // `visitDIAssignIDMetadata`: only an alloca, a store or an
                // intrinsic call may carry an assignment id.
                let assignable = match &instruction.kind {
                    InstKind::Alloca { .. } | InstKind::Store { .. } => true,
                    InstKind::Call { data, .. } => matches!(
                        data.callee.kind(),
                        OperandKind::Function(callee)
                            if module.functions.try_get(callee).is_some_and(|callee| {
                                module.name(callee.name).starts_with("llvm.")
                            })
                    ),
                    _ => false,
                };
                if !assignable {
                    for attachment in metadata.metadata {
                        if attachment.kind == "DIAssignID" {
                            self.fail(
                                "!DIAssignID attached to unexpected instruction kind",
                                [Some(Dump::Inst(func_id, inst, None)), node(attachment.node)],
                            );
                        }
                    }
                }
                self.visit_instruction_metadata(
                    func_id,
                    inst,
                    metadata.debug_loc,
                    metadata.metadata,
                );
            }
        }
    }

    /// The end of `Verifier::visitInstruction`.
    fn visit_instruction_metadata(
        &mut self,
        func_id: FuncId,
        inst: InstId,
        debug_loc: Option<MetadataId>,
        attachments: &[MetadataAttachment],
    ) {
        if let Some(id) = debug_loc {
            let Some(location) = self.location(id) else {
                self.fail(
                    "invalid !dbg metadata attachment",
                    [Some(Dump::Inst(func_id, inst, None)), node(id)],
                );
                return;
            };
            self.visit_md_node(id, true);
            if location.atom_group != 0 {
                let subprogram = self.subprogram_of(location.scope);
                let enabled = subprogram.is_some_and(|sp| {
                    matches!(
                        self.kind(sp),
                        Some(DebugKind::Subprogram {
                            key_instructions: true,
                            ..
                        })
                    )
                });
                if !enabled {
                    self.fail(
                        "DbgLoc uses atomGroup but DISubprogram doesn't have Key Instructions enabled",
                        [node(id), md(subprogram)],
                    );
                    return;
                }
            }
        }
        for attachment in by_kind(attachments).iter() {
            if self.is_md_node(attachment.node) {
                self.visit_md_node(attachment.node, attachment.kind == "llvm.loop");
            }
        }
    }

    /// `Verifier::visitMDNode`: checks `root` and every node it reaches
    /// that no walk has reached before, breadth first.
    fn visit_md_node(&mut self, root: MetadataId, allow_locations: bool) {
        // Every check of a walk is about a debug node or a location: without
        // one in the module, no walk can fail.
        if !self.has_debug_nodes || !self.mark(root) {
            return;
        }
        let mut queue = std::mem::take(&mut self.queue);
        let mut operands = std::mem::take(&mut self.operands);
        queue.clear();
        queue.push_back(root);
        self.walk(&mut queue, &mut operands, allow_locations);
        self.queue = queue;
        self.operands = operands;
    }

    fn walk(
        &mut self,
        queue: &mut VecDeque<MetadataId>,
        operands: &mut Vec<MetadataId>,
        allow_locations: bool,
    ) {
        while let Some(current) = queue.pop_front() {
            self.visit_node(current);
            if self.is_scope(current) && self.has_scope_cycle(Some(current)) {
                self.fail(
                    "DIScope scope chain must not contain a cycle",
                    [node(current)],
                );
            }
            operands.clear();
            match self.get(current) {
                Some(Metadata::Node { operands: list, .. }) => {
                    operands.extend(list.iter().filter_map(|operand| match operand {
                        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
                        MetadataOperand::Null => None,
                    }));
                }
                Some(Metadata::Debug(debug)) => debug.push_metadata_refs(operands),
                Some(Metadata::Location { location, .. }) => location.push_metadata_refs(operands),
                _ => {}
            }
            for &operand in operands.iter() {
                let md_node = match self.get(operand) {
                    Some(Metadata::Location { .. }) => {
                        if !allow_locations {
                            self.fail(
                                "DILocation not allowed within this metadata node",
                                [node(current), node(operand)],
                            );
                            return;
                        }
                        true
                    }
                    Some(Metadata::Node { .. }) => true,
                    Some(Metadata::Debug(debug)) => {
                        !matches!(debug.kind, DebugKind::ArgList { .. })
                    }
                    _ => false,
                };
                if md_node && self.mark(operand) {
                    queue.push_back(operand);
                }
            }
        }
    }

    /// Adds `id` to the current function's `Seen` set; false if it was in.
    fn insert_seen(&mut self, id: MetadataId) -> bool {
        match self.seen.get_mut(id.index()) {
            Some(stamp) if *stamp != self.seen_generation => {
                *stamp = self.seen_generation;
                true
            }
            _ => false,
        }
    }

    /// Marks `id` visited; false if it already was.
    fn mark(&mut self, id: MetadataId) -> bool {
        match self.visited.get_mut(id.index()) {
            Some(visited) if !*visited => {
                *visited = true;
                true
            }
            _ => false,
        }
    }

    /// The `visit<Class>` for one node.
    fn visit_node(&mut self, id: MetadataId) {
        if let Some(location) = self.location(id) {
            self.visit_location(id, location);
            return;
        }
        let Some(kind) = self.kind(id) else {
            return;
        };
        match kind {
            DebugKind::Generic { tag, .. } => {
                if *tag == 0 {
                    self.fail("invalid tag", [node(id)]);
                }
            }
            DebugKind::SubrangeType { .. } => self.visit_subrange_type(id, kind),
            DebugKind::Subrange { .. } => self.visit_subrange(id, kind),
            DebugKind::GenericSubrange { .. } => self.visit_generic_subrange(id, kind),
            DebugKind::BasicType { .. } => self.visit_basic_type(id, kind),
            DebugKind::FixedPointType { .. } => self.visit_fixed_point_type(id, kind),
            DebugKind::StringType { .. } => self.visit_string_type(id, kind),
            DebugKind::DerivedType { .. } => self.visit_derived_type(id, kind),
            DebugKind::CompositeType { .. } => self.visit_composite_type(id, kind),
            DebugKind::SubroutineType { .. } => self.visit_subroutine_type(id, kind),
            DebugKind::File { .. } => self.visit_file(id, kind),
            DebugKind::CompileUnit { .. } => self.visit_compile_unit(id, kind),
            DebugKind::Subprogram { .. } => self.visit_subprogram(id, kind),
            DebugKind::LexicalBlock { line, column, .. } => {
                self.visit_lexical_block_base(id, kind);
                if *line == 0 && *column != 0 {
                    self.fail("cannot have column info without line info", [node(id)]);
                }
            }
            DebugKind::LexicalBlockFile { .. } => self.visit_lexical_block_base(id, kind),
            DebugKind::CommonBlock {
                scope, declaration, ..
            } => {
                if let Some(scope) = *scope
                    && !self.is_scope(scope)
                {
                    self.fail("invalid scope ref", [node(id), node(scope)]);
                    return;
                }
                if let Some(declaration) = *declaration
                    && !matches!(
                        self.kind(declaration),
                        Some(DebugKind::GlobalVariable { .. })
                    )
                {
                    self.fail("invalid declaration", [node(id), node(declaration)]);
                }
            }
            DebugKind::Namespace { scope, .. } => {
                if let Some(scope) = *scope
                    && !self.is_scope(scope)
                {
                    self.fail("invalid scope ref", [node(id), node(scope)]);
                }
            }
            DebugKind::Macro { macinfo, name, .. } => {
                if !matches!(*macinfo, 1 | 2) {
                    self.fail("invalid macinfo type", [node(id)]);
                    return;
                }
                if self.string_is_empty(*name) {
                    self.fail("anonymous macro", [node(id)]);
                }
            }
            DebugKind::MacroFile {
                macinfo,
                file,
                nodes,
                ..
            } => {
                if *macinfo != 3 {
                    self.fail("invalid macinfo type", [node(id)]);
                    return;
                }
                if let Some(file) = *file
                    && !self.is_file(file)
                {
                    self.fail("invalid file", [node(id), node(file)]);
                    return;
                }
                if let Some(list) = *nodes {
                    self.check_macro_list(id, list);
                }
            }
            DebugKind::Module { name, .. } => {
                if self.string_is_empty(*name) {
                    self.fail("anonymous module", [node(id)]);
                }
            }
            DebugKind::TemplateTypeParameter { ty, .. } => {
                if !self.null_or_type(*ty) {
                    self.fail("invalid type ref", [node(id), md(*ty)]);
                }
            }
            DebugKind::TemplateValueParameter { tag, ty, .. } => {
                // `visitDITemplateParameter` returns on its own failure;
                // the tag check still runs.
                if !self.null_or_type(*ty) {
                    self.fail("invalid type ref", [node(id), md(*ty)]);
                }
                if !matches!(
                    *tag,
                    TAG_TEMPLATE_VALUE_PARAMETER
                        | TAG_GNU_TEMPLATE_TEMPLATE_PARAM
                        | TAG_GNU_TEMPLATE_PARAMETER_PACK
                ) {
                    self.fail("invalid tag", [node(id)]);
                }
            }
            DebugKind::GlobalVariable { .. } => self.visit_global_variable(id, kind),
            DebugKind::LocalVariable { .. } => self.visit_local_variable(id, kind),
            DebugKind::AssignId => {
                if !self.is_distinct(id) {
                    self.fail("DIAssignID must be distinct", [node(id)]);
                }
            }
            DebugKind::Label { scope, file, .. } => {
                if let Some(scope) = *scope
                    && !self.is_scope(scope)
                {
                    self.fail("invalid scope", [node(id), node(scope)]);
                    return;
                }
                if let Some(file) = *file
                    && !self.is_file(file)
                {
                    self.fail("invalid file", [node(id), node(file)]);
                    return;
                }
                if !scope.is_some_and(|scope| self.is_local_scope(scope)) {
                    self.fail("label requires a valid scope", [node(id), md(*scope)]);
                }
            }
            DebugKind::Expression { elements } => {
                if !self.expression_facts(id, elements).valid {
                    self.fail("invalid expression", [node(id)]);
                }
            }
            DebugKind::GlobalVariableExpression { .. } => {
                self.visit_global_variable_expression(id);
            }
            DebugKind::ObjCProperty { ty, file, .. } => {
                if let Some(ty) = *ty
                    && !self.is_type(ty)
                {
                    self.fail("invalid type ref", [node(id), node(ty)]);
                    return;
                }
                if let Some(file) = *file
                    && !self.is_file(file)
                {
                    self.fail("invalid file", [node(id), node(file)]);
                }
            }
            DebugKind::ImportedEntity {
                tag, scope, entity, ..
            } => {
                if !matches!(*tag, TAG_IMPORTED_MODULE | TAG_IMPORTED_DECLARATION) {
                    self.fail("invalid tag", [node(id)]);
                    return;
                }
                if let Some(scope) = *scope
                    && !self.is_scope(scope)
                {
                    self.fail("invalid scope for imported entity", [node(id), node(scope)]);
                    return;
                }
                if !entity.is_none_or(|entity| self.is_di_node(entity)) {
                    self.fail("invalid imported entity", [node(id), md(*entity)]);
                }
            }
            DebugKind::Enumerator { .. } | DebugKind::ArgList { .. } => {}
        }
    }

    fn visit_location(&mut self, id: MetadataId, location: &DebugLocation) {
        let scope = location.scope;
        if !scope.is_some_and(|scope| self.is_local_scope(scope)) {
            self.fail("location requires a valid scope", [node(id), md(scope)]);
            return;
        }
        if let Some(inlined_at) = location.inlined_at
            && self.location(inlined_at).is_none()
        {
            self.fail(
                "inlined-at should be a location",
                [node(id), node(inlined_at)],
            );
            return;
        }
        if let Some(scope) = scope
            && self.is_subprogram(scope)
            && !self.is_definition(scope)
        {
            self.fail("scope points into the type hierarchy", [node(id)]);
        }
    }

    /// `visitDIScope`: a scope's file must be a file.
    fn visit_scope_file(&mut self, id: MetadataId, file: Option<MetadataId>) {
        if let Some(file) = file
            && !self.is_file(file)
        {
            self.fail("invalid file", [node(id), node(file)]);
        }
    }

    /// `visitDIType`, common to every type.
    fn visit_type(&mut self, id: MetadataId, kind: &DebugKind) {
        let (scope, file, line) = type_parts(kind);
        if !scope.is_none_or(|scope| self.is_scope(scope)) {
            self.fail("invalid scope", [node(id), md(scope)]);
            return;
        }
        self.visit_scope_file(id, file);
        if file.is_none() && line != 0 {
            self.fail(
                "line specified with no file",
                [node(id), Some(Dump::Number(u64::from(line)))],
            );
        }
    }

    fn visit_subrange_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let DebugKind::SubrangeType {
            base_type,
            lower_bound,
            upper_bound,
            stride,
            bias,
            size,
            ..
        } = kind
        else {
            return;
        };
        if !self.null_or_type(*base_type) {
            self.fail("BaseType must be a type", []);
            return;
        }
        let bound_or_type =
            |this: &Self, id: MetadataId| this.is_bound(id) || this.is_derived_type(id);
        if !lower_bound.is_none_or(|bound| bound_or_type(self, bound)) {
            self.fail(
                "LowerBound must be signed constant or DIVariable or DIExpression or DIDerivedType",
                [node(id)],
            );
            return;
        }
        if !upper_bound.is_none_or(|bound| bound_or_type(self, bound)) {
            self.fail(
                "UpperBound must be signed constant or DIVariable or DIExpression or DIDerivedType",
                [node(id)],
            );
            return;
        }
        if !stride.is_none_or(|bound| self.is_bound(bound)) {
            self.fail(
                "Stride must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        if !bias.is_none_or(|bound| self.is_bound(bound)) {
            self.fail(
                "Bias must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        if !size.is_none_or(|size| self.is_constant(size)) {
            self.fail("SizeInBits must be a constant", []);
        }
    }

    fn visit_subrange(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::Subrange {
            count,
            lower_bound,
            upper_bound,
            stride,
        } = kind
        else {
            return;
        };
        if count.is_some() && upper_bound.is_some() {
            self.fail(
                "Subrange can have any one of count or upperBound",
                [node(id)],
            );
            return;
        }
        if !count.is_none_or(|count| self.is_bound(count)) {
            self.fail(
                "Count must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        if let Some(value) = count.and_then(|count| self.constant_signed(count))
            && value < -1
        {
            self.fail("invalid subrange count", [node(id)]);
            return;
        }
        for (bound, message) in [
            (
                lower_bound,
                "LowerBound must be signed constant or DIVariable or DIExpression",
            ),
            (
                upper_bound,
                "UpperBound must be signed constant or DIVariable or DIExpression",
            ),
            (
                stride,
                "Stride must be signed constant or DIVariable or DIExpression",
            ),
        ] {
            if !bound.is_none_or(|bound| self.is_bound(bound)) {
                self.fail(message, [node(id)]);
                return;
            }
        }
    }

    fn visit_generic_subrange(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::GenericSubrange {
            count,
            lower_bound,
            upper_bound,
            stride,
        } = kind
        else {
            return;
        };
        let variable_or_expression =
            |this: &Self, id: MetadataId| this.is_variable(id) || this.is_expression(id);
        if count.is_some() && upper_bound.is_some() {
            self.fail(
                "GenericSubrange can have any one of count or upperBound",
                [node(id)],
            );
            return;
        }
        if !count.is_none_or(|count| variable_or_expression(self, count)) {
            self.fail(
                "Count must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        let Some(lower_bound) = *lower_bound else {
            self.fail("GenericSubrange must contain lowerBound", [node(id)]);
            return;
        };
        if !variable_or_expression(self, lower_bound) {
            self.fail(
                "LowerBound must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        if !upper_bound.is_none_or(|bound| variable_or_expression(self, bound)) {
            self.fail(
                "UpperBound must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
            return;
        }
        let Some(stride) = *stride else {
            self.fail("GenericSubrange must contain stride", [node(id)]);
            return;
        };
        if !variable_or_expression(self, stride) {
            self.fail(
                "Stride must be signed constant or DIVariable or DIExpression",
                [node(id)],
            );
        }
    }

    fn visit_basic_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let (tag, size) = match kind {
            DebugKind::BasicType { tag, size, .. }
            | DebugKind::FixedPointType { tag, size, .. } => (*tag, *size),
            _ => return,
        };
        if !matches!(tag, TAG_BASE_TYPE | TAG_UNSPECIFIED_TYPE | TAG_STRING_TYPE) {
            self.fail("invalid tag", [node(id)]);
            return;
        }
        if !size.is_none_or(|size| self.is_constant(size)) {
            self.fail("SizeInBits must be a constant", []);
        }
    }

    fn visit_fixed_point_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_basic_type(id, kind);
        let DebugKind::FixedPointType {
            tag,
            encoding,
            kind: fixed_kind,
            factor,
            ratio,
            ..
        } = kind
        else {
            return;
        };
        const RATIONAL: u32 = 2;
        if *tag != TAG_BASE_TYPE {
            self.fail("invalid tag", [node(id)]);
        } else if !matches!(*encoding, ATE_SIGNED_FIXED | ATE_UNSIGNED_FIXED) {
            self.fail("invalid encoding", [node(id)]);
        } else if *fixed_kind > RATIONAL {
            self.fail("invalid kind", [node(id)]);
        } else if *fixed_kind == RATIONAL && *factor != 0 {
            self.fail("factor should be 0 for rationals", [node(id)]);
        } else if *fixed_kind != RATIONAL && ratio.iter().any(|value| !value.is_zero()) {
            self.fail(
                "numerator and denominator should be 0 for non-rationals",
                [node(id)],
            );
        }
    }

    fn visit_string_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let DebugKind::StringType { tag, char_type, .. } = kind else {
            return;
        };
        if *tag != TAG_STRING_TYPE {
            self.fail("invalid tag", [node(id)]);
            return;
        }
        if let Some(char_type) = *char_type
            && !self.is_type(char_type)
        {
            self.fail("invalid character type", [node(id), node(char_type)]);
        }
    }

    fn visit_derived_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let DebugKind::DerivedType {
            tag,
            base_type,
            size,
            flags,
            extra_data,
            address_space,
            ..
        } = kind
        else {
            return;
        };
        let tag = *tag;
        let valid_tag = matches!(
            tag,
            TAG_TYPEDEF
                | TAG_POINTER_TYPE
                | TAG_PTR_TO_MEMBER_TYPE
                | TAG_REFERENCE_TYPE
                | TAG_RVALUE_REFERENCE_TYPE
                | TAG_CONST_TYPE
                | TAG_IMMUTABLE_TYPE
                | TAG_VOLATILE_TYPE
                | TAG_RESTRICT_TYPE
                | TAG_ATOMIC_TYPE
                | TAG_LLVM_PTRAUTH_TYPE
                | TAG_MEMBER
                | TAG_INHERITANCE
                | TAG_FRIEND
                | TAG_SET_TYPE
                | TAG_TEMPLATE_ALIAS
        ) || (tag == TAG_VARIABLE && flags & FLAG_STATIC_MEMBER != 0);
        if !valid_tag {
            self.fail("invalid tag", [node(id)]);
            return;
        }
        let extra = *extra_data;
        if tag == TAG_PTR_TO_MEMBER_TYPE {
            if !self.null_or_type(extra) {
                self.fail("invalid pointer to member type", [node(id), md(extra)]);
                return;
            }
        } else if tag == TAG_TEMPLATE_ALIAS {
            if !extra.is_none_or(|extra| self.is_tuple(extra)) {
                self.fail("invalid template parameters", [node(id), md(extra)]);
                return;
            }
        } else if matches!(tag, TAG_INHERITANCE | TAG_MEMBER | TAG_VARIABLE) {
            let valid = match extra {
                None => true,
                Some(extra) => {
                    self.is_constant(extra)
                        || matches!(self.get(extra), Some(Metadata::String(_)))
                        || matches!(self.kind(extra), Some(DebugKind::ObjCProperty { .. }))
                        || (self.is_tuple(extra) && {
                            let mut operands = self.tuple_operands(extra);
                            operands.len() == 1
                                && operands
                                    .next()
                                    .flatten()
                                    .is_some_and(|operand| self.is_constant(operand))
                        })
                }
            };
            if !valid {
                self.fail(
                    "extraData must be ConstantAsMetadata, MDString, DIObjCProperty, or MDTuple with single ConstantAsMetadata operand",
                    [node(id), md(extra)],
                );
                return;
            }
        }
        if tag == TAG_SET_TYPE
            && let Some(base) = *base_type
        {
            let valid = match self.kind(base) {
                Some(DebugKind::CompositeType { tag, .. }) => *tag == TAG_ENUMERATION_TYPE,
                Some(DebugKind::SubrangeType { .. }) => true,
                Some(
                    DebugKind::BasicType { encoding, .. }
                    | DebugKind::FixedPointType { encoding, .. },
                ) => matches!(
                    *encoding,
                    ATE_UNSIGNED | ATE_SIGNED | ATE_UNSIGNED_CHAR | ATE_SIGNED_CHAR | ATE_BOOLEAN
                ),
                _ => false,
            };
            if !valid {
                self.fail("invalid set base type", [node(id), node(base)]);
                return;
            }
        }
        if !self.null_or_type(*base_type) {
            self.fail("invalid base type", [node(id), md(*base_type)]);
            return;
        }
        if address_space.is_some()
            && !matches!(
                tag,
                TAG_POINTER_TYPE | TAG_REFERENCE_TYPE | TAG_RVALUE_REFERENCE_TYPE
            )
        {
            self.fail(
                "DWARF address space only applies to pointer or reference types",
                [node(id)],
            );
            return;
        }
        if !size.is_none_or(|size| self.is_bound(size)) {
            self.fail(
                "SizeInBits must be a constant or DIVariable or DIExpression",
                [],
            );
        }
    }

    /// `visitTemplateParams`.
    fn visit_template_params(&mut self, id: MetadataId, params: MetadataId) {
        if !self.is_tuple(params) {
            self.fail("invalid template params", [node(id), node(params)]);
            return;
        }
        for operand in self.tuple_operands(params) {
            let valid = operand.is_some_and(|operand| {
                matches!(
                    self.kind(operand),
                    Some(
                        DebugKind::TemplateTypeParameter { .. }
                            | DebugKind::TemplateValueParameter { .. }
                    )
                )
            });
            if !valid {
                self.fail(
                    "invalid template parameter",
                    [node(id), node(params), md(operand)],
                );
                return;
            }
        }
    }

    fn visit_composite_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let DebugKind::CompositeType {
            tag,
            base_type,
            size,
            flags,
            elements,
            vtable_holder,
            template_params,
            discriminator,
            data_location,
            associated,
            allocated,
            rank,
            ..
        } = kind
        else {
            return;
        };
        let tag = *tag;
        if !matches!(
            tag,
            TAG_ARRAY_TYPE
                | TAG_STRUCTURE_TYPE
                | TAG_UNION_TYPE
                | TAG_ENUMERATION_TYPE
                | TAG_CLASS_TYPE
                | TAG_VARIANT_PART
                | TAG_VARIANT
                | TAG_NAMELIST
        ) {
            self.fail("invalid tag", [node(id)]);
            return;
        }
        if !self.null_or_type(*base_type) {
            self.fail("invalid base type", [node(id), md(*base_type)]);
            return;
        }
        if !elements.is_none_or(|elements| self.is_tuple(elements)) {
            self.fail("invalid composite elements", [node(id), md(*elements)]);
            return;
        }
        if !self.null_or_type(*vtable_holder) {
            self.fail("invalid vtable holder", [node(id), md(*vtable_holder)]);
            return;
        }
        if has_conflicting_reference_flags(*flags) {
            self.fail("invalid reference flags", [node(id)]);
            return;
        }
        if flags & FLAG_BLOCK_BYREF_STRUCT != 0 {
            self.fail(
                "DIBlockByRefStruct on DICompositeType is no longer supported",
                [node(id)],
            );
            return;
        }
        let elements = *elements;
        let element_list = || {
            elements
                .into_iter()
                .flat_map(|elements| self.tuple_operands(elements))
        };
        if element_list().any(|element| element.is_none()) {
            self.fail(
                "DISubprogram contains null entry in `elements` field",
                [node(id)],
            );
            return;
        }
        if flags & FLAG_VECTOR != 0 {
            let mut list = element_list();
            let first = list.next().flatten();
            let valid = list.next().is_none()
                && first.and_then(|element| self.tag(element)) == Some(TAG_SUBRANGE_TYPE);
            if !valid {
                self.fail(
                    "invalid vector, expected one element of type subrange",
                    [node(id)],
                );
                return;
            }
        }
        if let Some(params) = *template_params {
            self.visit_template_params(id, params);
        }
        if let Some(discriminator) = *discriminator
            && !(self.is_derived_type(discriminator) && tag == TAG_VARIANT_PART)
        {
            self.fail("discriminator can only appear on variant part", []);
            return;
        }
        for (field, message) in [
            (data_location, "dataLocation can only appear in array type"),
            (associated, "associated can only appear in array type"),
            (allocated, "allocated can only appear in array type"),
            (rank, "rank can only appear in array type"),
        ] {
            if field.is_some() && tag != TAG_ARRAY_TYPE {
                self.fail(message, []);
                return;
            }
        }
        if tag == TAG_ARRAY_TYPE && base_type.is_none() {
            self.fail("array types must have a base type", [node(id)]);
            return;
        }
        if !size.is_none_or(|size| self.is_bound(size)) {
            self.fail(
                "SizeInBits must be a constant or DIVariable or DIExpression",
                [],
            );
        }
    }

    fn visit_subroutine_type(&mut self, id: MetadataId, kind: &DebugKind) {
        self.visit_type(id, kind);
        let DebugKind::SubroutineType { flags, types, .. } = kind else {
            return;
        };
        if let Some(types) = *types {
            if !self.is_tuple(types) {
                self.fail("invalid composite elements", [node(id), node(types)]);
                return;
            }
            for operand in self.tuple_operands(types) {
                if !self.null_or_type(operand) {
                    self.fail(
                        "invalid subroutine type ref",
                        [node(id), node(types), md(operand)],
                    );
                    return;
                }
            }
        }
        if has_conflicting_reference_flags(*flags) {
            self.fail("invalid reference flags", [node(id)]);
        }
    }

    fn visit_file(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::File {
            checksum_kind,
            checksum,
            ..
        } = kind
        else {
            return;
        };
        let Some(checksum) = *checksum else {
            return;
        };
        if *checksum_kind > 3 {
            self.fail("invalid checksum kind", [node(id)]);
            return;
        }
        let size = match checksum_kind {
            1 => 32,
            2 => 40,
            3 => 64,
            _ => return,
        };
        let value: &[u8] = match self.get(checksum) {
            Some(Metadata::String(text)) => text,
            _ => &[],
        };
        if value.len() != size {
            self.fail("invalid checksum length", [node(id)]);
            return;
        }
        if !value.iter().all(u8::is_ascii_hexdigit) {
            self.fail("invalid checksum", [node(id)]);
        }
    }

    fn visit_compile_unit(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::CompileUnit {
            file,
            emission_kind,
            dialect,
            enums,
            retained_types,
            globals,
            imports,
            macros,
            ..
        } = kind
        else {
            return;
        };
        if !self.is_distinct(id) {
            self.fail("compile units must be distinct", [node(id)]);
            return;
        }
        let Some(file) = file.filter(|&file| self.is_file(file)) else {
            self.fail("invalid file", [node(id), md(*file)]);
            return;
        };
        let filename = match self.kind(file) {
            Some(DebugKind::File { filename, .. }) => *filename,
            _ => None,
        };
        if self.string_is_empty(filename) {
            self.fail("invalid filename", [node(id), node(file)]);
            return;
        }
        if *emission_kind > 3 {
            self.fail("invalid emission kind", [node(id)]);
            return;
        }
        if *dialect > 2 {
            self.fail("invalid language dialect", [node(id)]);
            return;
        }
        if let Some(list) = *enums {
            if !self.is_tuple(list) {
                self.fail("invalid enum list", [node(id), node(list)]);
                return;
            }
            for operand in self.tuple_operands(list) {
                let scope = match operand.and_then(|operand| self.kind(operand)) {
                    Some(DebugKind::CompositeType { tag, scope, .. })
                        if *tag == TAG_ENUMERATION_TYPE =>
                    {
                        *scope
                    }
                    _ => {
                        self.fail("invalid enum type", [node(id), node(list), md(operand)]);
                        return;
                    }
                };
                if scope.is_some_and(|scope| self.is_scope(scope) && self.is_local_scope(scope)) {
                    self.fail(
                        "function-local enum in a DICompileUnit's enum list",
                        [node(id), node(list), md(operand)],
                    );
                    return;
                }
            }
        }
        if let Some(list) = *retained_types {
            if !self.is_tuple(list) {
                self.fail("invalid retained type list", [node(id), node(list)]);
                return;
            }
            for operand in self.tuple_operands(list) {
                let valid = operand.is_some_and(|operand| {
                    self.is_type(operand)
                        || (self.is_subprogram(operand) && !self.is_definition(operand))
                });
                if !valid {
                    self.fail("invalid retained type", [node(id), md(operand)]);
                    return;
                }
            }
        }
        if let Some(list) = *globals {
            if !self.is_tuple(list) {
                self.fail("invalid global variable list", [node(id), node(list)]);
                return;
            }
            for operand in self.tuple_operands(list) {
                let variable = match operand.and_then(|operand| self.kind(operand)) {
                    Some(DebugKind::GlobalVariableExpression { variable, .. }) => *variable,
                    _ => {
                        self.fail("invalid global variable ref", [node(id), md(operand)]);
                        return;
                    }
                };
                let scope = match variable.and_then(|variable| self.kind(variable)) {
                    Some(DebugKind::GlobalVariable { scope, .. }) => *scope,
                    _ => None,
                };
                if scope.is_some_and(|scope| self.is_local_scope(scope)) {
                    self.fail(
                        "function-local variables are not allowed in a DICompileUnit's global variables list",
                        [node(id), md(operand)],
                    );
                    return;
                }
            }
        }
        if let Some(list) = *imports {
            if !self.is_tuple(list) {
                self.fail("invalid imported entity list", [node(id), node(list)]);
                return;
            }
            for operand in self.tuple_operands(list) {
                let scope = match operand.and_then(|operand| self.kind(operand)) {
                    Some(DebugKind::ImportedEntity { scope, .. }) => *scope,
                    _ => {
                        self.fail("invalid imported entity ref", [node(id), md(operand)]);
                        return;
                    }
                };
                if scope.is_some_and(|scope| self.is_local_scope(scope)) {
                    self.fail(
                        "function-local imports are not allowed in a DICompileUnit's imported entities list",
                        [node(id), md(operand)],
                    );
                    return;
                }
            }
        }
        if let Some(list) = *macros
            && !self.check_macro_list(id, list)
        {
            return;
        }
        self.compile_units.push(id);
    }

    /// The macro list of a compile unit or a macro file; false if a check
    /// failed.
    fn check_macro_list(&mut self, id: MetadataId, list: MetadataId) -> bool {
        if !self.is_tuple(list) {
            self.fail("invalid macro list", [node(id), node(list)]);
            return false;
        }
        for operand in self.tuple_operands(list) {
            let valid = operand.is_some_and(|operand| {
                matches!(
                    self.kind(operand),
                    Some(DebugKind::Macro { .. } | DebugKind::MacroFile { .. })
                )
            });
            if !valid {
                self.fail("invalid macro ref", [node(id), md(operand)]);
                return false;
            }
        }
        true
    }

    fn visit_subprogram(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::Subprogram {
            scope,
            file,
            line,
            ty,
            containing_type,
            flags,
            sp_flags,
            unit,
            template_params,
            declaration,
            retained_nodes,
            thrown_types,
            ..
        } = kind
        else {
            return;
        };
        if !scope.is_none_or(|scope| self.is_scope(scope)) {
            self.fail("invalid scope", [node(id), md(*scope)]);
            return;
        }
        match *file {
            Some(file) if !self.is_file(file) => {
                self.fail("invalid file", [node(id), node(file)]);
                return;
            }
            None if *line != 0 => {
                self.fail(
                    "line specified with no file",
                    [node(id), Some(Dump::Number(u64::from(*line)))],
                );
                return;
            }
            _ => {}
        }
        let Some(ty) = *ty else {
            self.fail("DISubprogram requires a non-null type", [node(id)]);
            return;
        };
        if !matches!(self.kind(ty), Some(DebugKind::SubroutineType { .. })) {
            self.fail("invalid subroutine type", [node(id), node(ty)]);
            return;
        }
        if !self.null_or_type(*containing_type) {
            self.fail("invalid containing type", [node(id), md(*containing_type)]);
            return;
        }
        if let Some(params) = *template_params {
            self.visit_template_params(id, params);
        }
        if let Some(declaration) = *declaration
            && !(self.is_subprogram(declaration) && !self.is_definition(declaration))
        {
            self.fail(
                "invalid subprogram declaration",
                [node(id), node(declaration)],
            );
            return;
        }
        if let Some(list) = *retained_nodes
            && !self.check_retained_nodes(id, *unit, list)
        {
            return;
        }
        if has_conflicting_reference_flags(*flags) {
            self.fail("invalid reference flags", [node(id)]);
            return;
        }
        let is_definition = sp_flags & SP_FLAG_DEFINITION != 0;
        if is_definition {
            if !self.is_distinct(id) {
                self.fail("subprogram definitions must be distinct", [node(id)]);
                return;
            }
            let Some(unit) = *unit else {
                self.fail(
                    "subprogram definitions must have a compile unit",
                    [node(id)],
                );
                return;
            };
            if !matches!(self.kind(unit), Some(DebugKind::CompileUnit { .. })) {
                self.fail("invalid unit type", [node(id), node(unit)]);
                return;
            }
        } else {
            if unit.is_some() {
                self.fail(
                    "subprogram declarations must not have a compile unit",
                    [node(id)],
                );
                return;
            }
            if declaration.is_some() {
                self.fail(
                    "subprogram declaration must not have a declaration field",
                    [],
                );
                return;
            }
        }
        if let Some(list) = *thrown_types {
            if !self.is_tuple(list) {
                self.fail("invalid thrown types list", [node(id), node(list)]);
                return;
            }
            for operand in self.tuple_operands(list) {
                if !operand.is_some_and(|operand| self.is_type(operand)) {
                    self.fail("invalid thrown type", [node(id), node(list), md(operand)]);
                    return;
                }
            }
        }
        if flags & FLAG_ALL_CALLS_DESCRIBED != 0 && !is_definition {
            self.fail(
                "DIFlagAllCallsDescribed must be attached to a definition",
                [],
            );
        }
    }

    /// The retained nodes of subprogram `id`; false if a check failed.
    fn check_retained_nodes(
        &mut self,
        id: MetadataId,
        unit: Option<MetadataId>,
        list: MetadataId,
    ) -> bool {
        if !self.is_tuple(list) {
            self.fail("invalid retained nodes list", [node(id), node(list)]);
            return false;
        }
        let mut args: FastHashMap<u32, MetadataId> = FastHashMap::default();
        for operand in self.tuple_operands(list) {
            let Some(retained) = operand else {
                self.fail("nullptr in retained nodes", [node(id), node(list)]);
                return false;
            };
            // `DISubprogram::getRawRetainedNodeScope`.
            let scope = match self.kind(retained) {
                Some(
                    DebugKind::LocalVariable { scope, .. }
                    | DebugKind::Label { scope, .. }
                    | DebugKind::ImportedEntity { scope, .. },
                ) => Some(*scope),
                Some(DebugKind::GlobalVariableExpression { variable, .. }) => {
                    Some(match variable.and_then(|variable| self.kind(variable)) {
                        Some(DebugKind::GlobalVariable { scope, .. }) => *scope,
                        _ => None,
                    })
                }
                Some(kind) if kind.is_type() => Some(type_parts(kind).0),
                _ => None,
            };
            let Some(scope) = scope else {
                self.fail(
                    "invalid retained nodes, expected DILocalVariable, DILabel, DIImportedEntity, DIType or DIGlobalVariableExpression",
                    [node(id), node(list), node(retained)],
                );
                return false;
            };
            let Some(scope) = scope.filter(|&scope| self.is_local_scope(scope)) else {
                self.fail(
                    "invalid retained nodes, retained node is not local",
                    [node(id), node(list), node(retained)],
                );
                return false;
            };
            let retained_subprogram = self.subprogram_of(Some(scope));
            if retained_subprogram != Some(id) {
                let retained_unit = match retained_subprogram.and_then(|sp| self.kind(sp)) {
                    Some(DebugKind::Subprogram { unit, .. }) => unit.filter(|&unit| {
                        matches!(self.kind(unit), Some(DebugKind::CompileUnit { .. }))
                    }),
                    _ => None,
                };
                self.fail(
                    "invalid retained nodes, retained node does not belong to subprogram",
                    [
                        node(id),
                        node(list),
                        node(retained),
                        node(scope),
                        md(retained_subprogram),
                        md(retained_unit),
                    ],
                );
                return false;
            }
            if let Some(DebugKind::LocalVariable { arg, .. }) = self.kind(retained)
                && *arg != 0
            {
                let first = *args.entry(*arg).or_insert(retained);
                if first != retained {
                    let unit = unit.filter(|&unit| {
                        matches!(self.kind(unit), Some(DebugKind::CompileUnit { .. }))
                    });
                    self.fail(
                        "invalid retained nodes, more than one local variable with the same argument index",
                        [node(id), md(unit), node(list), node(retained), node(first)],
                    );
                    return false;
                }
            }
        }
        true
    }

    fn visit_lexical_block_base(&mut self, id: MetadataId, kind: &DebugKind) {
        let (DebugKind::LexicalBlock { scope, .. } | DebugKind::LexicalBlockFile { scope, .. }) =
            kind
        else {
            return;
        };
        if !scope.is_some_and(|scope| self.is_local_scope(scope)) {
            self.fail("invalid local scope", [node(id), md(*scope)]);
            return;
        }
        if let Some(scope) = *scope
            && self.is_subprogram(scope)
            && !self.is_definition(scope)
        {
            self.fail("scope points into the type hierarchy", [node(id)]);
        }
    }

    /// `visitDIVariable`, common to every variable.
    fn visit_variable(
        &mut self,
        id: MetadataId,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
    ) {
        if let Some(scope) = scope
            && !self.is_scope(scope)
        {
            self.fail("invalid scope", [node(id), node(scope)]);
            return;
        }
        if let Some(file) = file
            && !self.is_file(file)
        {
            self.fail("invalid file", [node(id), node(file)]);
        }
    }

    fn visit_global_variable(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::GlobalVariable {
            scope,
            file,
            ty,
            is_definition,
            declaration,
            ..
        } = kind
        else {
            return;
        };
        self.visit_variable(id, *scope, *file);
        if !self.null_or_type(*ty) {
            self.fail("invalid type ref", [node(id), md(*ty)]);
            return;
        }
        if *is_definition && ty.is_none() {
            self.fail("missing global variable type", [node(id)]);
            return;
        }
        if let Some(member) = *declaration
            && !self.is_derived_type(member)
        {
            self.fail(
                "invalid static data member declaration",
                [node(id), node(member)],
            );
        }
    }

    fn visit_local_variable(&mut self, id: MetadataId, kind: &DebugKind) {
        let DebugKind::LocalVariable {
            scope, file, ty, ..
        } = kind
        else {
            return;
        };
        self.visit_variable(id, *scope, *file);
        if !self.null_or_type(*ty) {
            self.fail("invalid type ref", [node(id), md(*ty)]);
            return;
        }
        if !scope.is_some_and(|scope| self.is_local_scope(scope)) {
            self.fail(
                "local variable requires a valid scope",
                [node(id), md(*scope)],
            );
            return;
        }
        if let Some(ty) = *ty
            && matches!(self.kind(ty), Some(DebugKind::SubroutineType { .. }))
        {
            self.fail("invalid type", [node(id), node(ty)]);
        }
    }

    /// `visitDIGlobalVariableExpression`: from a walk, or directly for a
    /// global's `!dbg` attachment.
    fn visit_global_variable_expression(&mut self, id: MetadataId) {
        let Some(DebugKind::GlobalVariableExpression {
            variable,
            expression,
        }) = self.kind(id)
        else {
            return;
        };
        let Some(variable) = *variable else {
            self.fail("missing variable", []);
            return;
        };
        if let Some(kind) = self.kind(variable)
            && matches!(kind, DebugKind::GlobalVariable { .. })
        {
            self.visit_global_variable(variable, kind);
        }
        if let Some(expression) = *expression
            && let Some(DebugKind::Expression { elements }) = self.kind(expression)
        {
            // `visitDIExpression` returns on its own failure; the fragment
            // is still checked.
            let facts = self.expression_facts(expression, elements);
            if !facts.valid {
                self.fail("invalid expression", [node(expression)]);
            }
            if let Some(fragment) = facts.fragment {
                self.verify_fragment(variable, fragment, node(id));
            }
        }
    }

    /// `verifyFragmentExpression(Variable, Fragment, Desc)`.
    fn verify_fragment(&mut self, variable: MetadataId, fragment: (u64, u64), desc: Option<Dump>) {
        let Some(variable_size) = self.variable_size(variable) else {
            return;
        };
        let (offset, size) = fragment;
        // C++ keeps both in `unsigned`.
        let size = size as u32;
        let offset = offset as u32;
        if u64::from(size.wrapping_add(offset)) > variable_size {
            self.fail(
                "fragment is larger than or outside of variable",
                [desc, node(variable)],
            );
            return;
        }
        if u64::from(size) == variable_size {
            self.fail("fragment covers entire variable", [desc, node(variable)]);
        }
    }

    // ---- Debug records ---------------------------------------------------

    /// `visitDbgRecords` for one record.
    fn visit_record(&mut self, site: RecordSite, function: &Function, record: &DebugRecord) {
        if let Some(location) = record.debug_loc
            && self.location(location).is_some()
        {
            self.visit_md_node(location, true);
        }
        if record.kind == DebugRecordKind::Label {
            self.visit_label_record(site, record);
        } else {
            self.visit_variable_record(site, function, record);
            self.verify_record_fragment(site, record);
            self.verify_not_entry_value(site, function, record);
        }
    }

    fn visit_label_record(&mut self, site: RecordSite, record: &DebugRecord) {
        let label_scope = match record.label.and_then(|label| self.kind(label)) {
            Some(DebugKind::Label { scope, .. }) => *scope,
            _ => {
                self.fail(
                    "invalid #dbg_label intrinsic variable",
                    [site.record(), md(record.label)],
                );
                return;
            }
        };
        if record
            .debug_loc
            .is_some_and(|location| self.location(location).is_none())
        {
            return;
        }
        let Some(location_id) = record.debug_loc else {
            self.fail(
                "#dbg_label record requires a !dbg attachment",
                [site.record(), site.block(), site.function()],
            );
            return;
        };
        let location_scope = self
            .location(location_id)
            .and_then(|location| location.scope);
        let label_subprogram = self.subprogram_of(label_scope);
        let location_subprogram = self.subprogram_of(location_scope);
        let (Some(label_subprogram), Some(location_subprogram)) =
            (label_subprogram, location_subprogram)
        else {
            return;
        };
        if label_subprogram != location_subprogram {
            self.fail(
                "mismatched subprogram between #dbg_label label and !dbg attachment",
                [
                    site.record(),
                    site.block(),
                    site.function(),
                    md(record.label),
                    node(label_subprogram),
                    node(location_id),
                    node(location_subprogram),
                ],
            );
        }
    }

    /// `visit(DbgVariableRecord &)`.
    fn visit_variable_record(
        &mut self,
        site: RecordSite,
        function: &Function,
        record: &DebugRecord,
    ) {
        let location = record.location;
        let location_kind = location.and_then(|id| self.get(id));
        let arg_list = match location.and_then(|id| self.kind(id)) {
            Some(DebugKind::ArgList { values }) => Some(values),
            _ => None,
        };
        let is_value = location.is_some_and(|id| self.is_value(id));
        let empty_node = location.is_some_and(|id| self.is_empty_node(id));
        if !(is_value || arg_list.is_some() || empty_node) {
            self.fail(
                "invalid #dbg record address/value",
                [site.record(), md(location), site.block(), site.function()],
            );
            return;
        }
        if record.kind != DebugRecordKind::Assign
            && location.is_some_and(|id| matches!(self.kind(id), Some(DebugKind::AssignId)))
        {
            self.fail(
                "!DIAssignID should only be used by Assign DVRs.",
                [md(location), site.record()],
            );
            return;
        }
        if is_value && record.kind == DebugRecordKind::Declare {
            let ty = match location_kind {
                Some(Metadata::Value { ty, .. } | Metadata::LocalValue { ty, .. }) => *ty,
                _ => return,
            };
            if !matches!(self.module.types.get(ty), Type::Pointer(_) | Type::Int(_)) {
                self.fail(
                    "location of #dbg_declare must be a pointer or int",
                    [site.record(), md(location), site.block(), site.function()],
                );
                return;
            }
        }
        let variable = match record.variable {
            Some(variable)
                if matches!(self.kind(variable), Some(DebugKind::LocalVariable { .. })) =>
            {
                variable
            }
            other => {
                self.fail(
                    "invalid #dbg record variable",
                    [site.record(), md(other), site.block(), site.function()],
                );
                return;
            }
        };
        self.visit_md_node(variable, false);
        let (expression, elements) = match record
            .expression
            .and_then(|id| self.kind(id).map(|kind| (id, kind)))
        {
            Some((id, DebugKind::Expression { elements })) => (id, elements),
            _ => {
                self.fail(
                    "invalid #dbg record expression",
                    [
                        site.record(),
                        md(record.expression),
                        site.block(),
                        site.function(),
                    ],
                );
                return;
            }
        };
        self.visit_md_node(expression, false);
        let facts = self.expression_facts(expression, elements);
        if facts.valid && (is_value || arg_list.is_some()) {
            let location_ops = arg_list.map_or(1, Vec::len);
            let values: Vec<MetadataId> = match arg_list {
                Some(values) => values.clone(),
                None => location.into_iter().collect(),
            };
            let kill = (location_ops == 0 && !facts.complex)
                || values.iter().any(|&value| self.is_undef_value(value));
            if !kill && facts.location_ops > location_ops as u64 {
                self.fail(
                    "#dbg record expression references nonexistent location operand",
                    [
                        site.record(),
                        node(expression),
                        site.block(),
                        site.function(),
                    ],
                );
                return;
            }
        }
        if record.kind == DebugRecordKind::Assign {
            let Some(assign_id) = record
                .assign_id
                .filter(|&id| matches!(self.kind(id), Some(DebugKind::AssignId)))
            else {
                self.fail(
                    "invalid #dbg_assign DIAssignID",
                    [
                        site.record(),
                        md(record.assign_id),
                        site.block(),
                        site.function(),
                    ],
                );
                return;
            };
            self.visit_md_node(assign_id, false);
            let address_valid = record
                .address
                .is_some_and(|address| self.is_value(address) || self.is_empty_node(address));
            if !address_valid {
                self.fail(
                    "invalid #dbg_assign address",
                    [
                        site.record(),
                        md(record.address),
                        site.block(),
                        site.function(),
                    ],
                );
                return;
            }
            let Some(address_expression) = record
                .address_expression
                .filter(|&id| self.is_expression(id))
            else {
                self.fail(
                    "invalid #dbg_assign address expression",
                    [
                        site.record(),
                        md(record.address_expression),
                        site.block(),
                        site.function(),
                    ],
                );
                return;
            };
            self.visit_md_node(address_expression, false);
        }
        let (variable_scope, variable_type) = match self.kind(variable) {
            Some(DebugKind::LocalVariable { scope, ty, .. }) => (*scope, *ty),
            _ => return,
        };
        if !self.null_or_type(variable_type) {
            self.fail(
                "invalid type ref",
                [
                    node(variable),
                    md(variable_type),
                    site.block(),
                    site.function(),
                ],
            );
            return;
        }
        let Some(location_id) = record.debug_loc.filter(|&id| self.location(id).is_some()) else {
            self.fail(
                "invalid #dbg record DILocation",
                [
                    site.record(),
                    md(record.debug_loc),
                    site.block(),
                    site.function(),
                ],
            );
            return;
        };
        let location_scope = self
            .location(location_id)
            .and_then(|location| location.scope);
        let variable_subprogram = self.subprogram_of(variable_scope);
        let location_subprogram = self.subprogram_of(location_scope);
        let (Some(variable_subprogram), Some(location_subprogram)) =
            (variable_subprogram, location_subprogram)
        else {
            return;
        };
        if variable_subprogram != location_subprogram {
            self.fail(
                "mismatched subprogram between #dbg record variable and DILocation",
                [
                    site.record(),
                    site.block(),
                    site.function(),
                    node(variable),
                    node(variable_subprogram),
                    node(location_id),
                    node(location_subprogram),
                    site.block(),
                    site.function(),
                ],
            );
            return;
        }
        let _ = function;
        self.verify_fn_args(site, record, variable, location_id);
    }

    /// `verifyFnArgs`: two variables may not describe one argument.
    fn verify_fn_args(
        &mut self,
        site: RecordSite,
        _record: &DebugRecord,
        variable: MetadataId,
        location: MetadataId,
    ) {
        if !self.has_debug_info {
            return;
        }
        if self
            .location(location)
            .is_some_and(|location| location.inlined_at.is_some())
        {
            return;
        }
        let arg = match self.kind(variable) {
            Some(DebugKind::LocalVariable { arg, .. }) => *arg,
            _ => return,
        };
        if arg == 0 {
            return;
        }
        let previous = self.function_args.insert(arg, variable);
        if let Some(previous) = previous
            && previous != variable
        {
            self.fail(
                "conflicting debug info for argument",
                [site.record(), node(previous), node(variable)],
            );
        }
    }

    /// `verifyFragmentExpression(const DbgVariableRecord &)`.
    fn verify_record_fragment(&mut self, site: RecordSite, record: &DebugRecord) {
        let Some(variable) = record
            .variable
            .filter(|&id| matches!(self.kind(id), Some(DebugKind::LocalVariable { .. })))
        else {
            return;
        };
        let Some(facts) = self.record_expression_facts(record) else {
            return;
        };
        let Some(fragment) = facts.fragment.filter(|_| facts.valid) else {
            return;
        };
        if matches!(
            self.kind(variable),
            Some(DebugKind::LocalVariable { flags, .. }) if flags & FLAG_ARTIFICIAL != 0
        ) {
            return;
        }
        self.verify_fragment(variable, fragment, site.record());
    }

    /// `verifyNotEntryValue`.
    fn verify_not_entry_value(
        &mut self,
        site: RecordSite,
        function: &Function,
        record: &DebugRecord,
    ) {
        let entry_value = self
            .record_expression_facts(record)
            .is_some_and(|facts| facts.valid && facts.entry_value);
        if !entry_value {
            return;
        }
        if let Some(location) = record.location {
            match self.get(location) {
                Some(Metadata::Value { .. }) if self.is_undef_value(location) => return,
                Some(Metadata::LocalValue { local, .. }) => {
                    let index = *local as usize;
                    if index < function.param_count() && self.is_swiftasync(function, index) {
                        return;
                    }
                }
                _ => {}
            }
        }
        self.fail(
            "Entry values are only allowed in MIR unless they target a swiftasync Argument",
            [site.record()],
        );
    }

    /// The facts of a record's expression, if it has one.
    fn record_expression_facts(&mut self, record: &DebugRecord) -> Option<ExpressionFacts> {
        let id = record.expression?;
        let DebugKind::Expression { elements } = self.kind(id)? else {
            return None;
        };
        Some(self.expression_facts(id, elements))
    }

    fn is_undef_value(&self, id: MetadataId) -> bool {
        match self.get(id) {
            Some(Metadata::Value { value, .. }) => matches!(
                self.module.constant(*value).kind,
                ConstKind::Undef | ConstKind::Poison
            ),
            _ => false,
        }
    }
}

/// Attachments in the order `getAllMetadata` gives them: sorted by kind
/// ID, so `!dbg` first and kinds the module named after the fixed ones.
/// They are almost always in this order already, and only if not is a copy
/// sorted. The printer asks for those of every instruction, and most have
/// none or one.
#[inline]
pub(crate) fn by_kind(attachments: &[MetadataAttachment]) -> Cow<'_, [MetadataAttachment]> {
    if attachments.len() < 2 {
        return Cow::Borrowed(attachments);
    }
    sorted_by_kind(attachments)
}

fn sorted_by_kind(attachments: &[MetadataAttachment]) -> Cow<'_, [MetadataAttachment]> {
    let rank = |attachment: &MetadataAttachment| metadata_kind_rank(&attachment.kind);
    if attachments.is_sorted_by_key(rank) {
        return Cow::Borrowed(attachments);
    }
    let mut copy = attachments.to_vec();
    copy.sort_by_key(rank);
    Cow::Owned(copy)
}

/// A type's scope, file and line: what `visitDIType` checks.
fn type_parts(kind: &DebugKind) -> (Option<MetadataId>, Option<MetadataId>, u32) {
    match kind {
        DebugKind::BasicType {
            scope, file, line, ..
        }
        | DebugKind::DerivedType {
            scope, file, line, ..
        }
        | DebugKind::CompositeType {
            scope, file, line, ..
        }
        | DebugKind::FixedPointType {
            scope, file, line, ..
        }
        | DebugKind::SubrangeType {
            scope, file, line, ..
        } => (*scope, *file, *line),
        _ => (None, None, 0),
    }
}

/// A type's size operand.
fn type_size(kind: &DebugKind) -> Option<MetadataId> {
    match kind {
        DebugKind::BasicType { size, .. }
        | DebugKind::StringType { size, .. }
        | DebugKind::DerivedType { size, .. }
        | DebugKind::CompositeType { size, .. }
        | DebugKind::FixedPointType { size, .. }
        | DebugKind::SubrangeType { size, .. } => *size,
        _ => None,
    }
}

/// `hasConflictingReferenceFlags`.
fn has_conflicting_reference_flags(flags: u32) -> bool {
    (flags & FLAG_LVALUE_REFERENCE != 0 && flags & FLAG_RVALUE_REFERENCE != 0)
        || (flags & FLAG_TYPE_PASS_BY_VALUE != 0 && flags & FLAG_TYPE_PASS_BY_REFERENCE != 0)
}

/// The operations of a valid expression, each with its arguments.
fn expression_ops(elements: &[u64]) -> impl Iterator<Item = (u64, &[u64])> {
    let mut index = 0;
    std::iter::from_fn(move || {
        let op = *elements.get(index)?;
        let size = crate::verify::di_expression_op_size(op).max(1);
        let end = (index + size).min(elements.len());
        let args = &elements[index + 1..end];
        index = end;
        Some((op, args))
    })
}

/// What the checks ask about a `DIExpression`, read in one pass.
#[derive(Clone, Copy)]
struct ExpressionFacts {
    /// `isValid`. The other facts are only meaningful when it holds, except
    /// `fragment`, which C++ also asks of an invalid expression.
    valid: bool,
    /// `getFragmentInfo`: the offset and size of the first
    /// `DW_OP_LLVM_fragment`, which a valid expression has last.
    fragment: Option<(u64, u64)>,
    /// `isComplex`.
    complex: bool,
    /// `isEntryValue`: a single-location expression whose first operation,
    /// after a leading `DW_OP_LLVM_arg 0`, is an entry value.
    entry_value: bool,
    /// How many location operands its `DW_OP_LLVM_arg`s need.
    location_ops: u64,
}

impl ExpressionFacts {
    fn new(elements: &[u64]) -> Self {
        let mut facts = Self {
            valid: crate::verify::valid_di_expression(elements),
            fragment: None,
            complex: false,
            entry_value: false,
            location_ops: 0,
        };
        // The first operation after a leading `DW_OP_LLVM_arg 0`, and
        // whether an argument is anywhere else.
        let mut first = None;
        let mut other_arg = false;
        for (index, (op, args)) in expression_ops(elements).enumerate() {
            match op {
                OP_LLVM_FRAGMENT if facts.fragment.is_none() && args.len() == 2 => {
                    facts.fragment = Some((args[0], args[1]));
                }
                OP_LLVM_ARG => {
                    let arg = args.first().copied();
                    let needed = arg.map_or(u64::MAX, |arg| arg.saturating_add(1));
                    facts.location_ops = facts.location_ops.max(needed);
                    other_arg |= index != 0 || arg != Some(0);
                }
                _ => {}
            }
            facts.complex |= !matches!(op, OP_LLVM_FRAGMENT | OP_LLVM_ARG | OP_LLVM_TAG_OFFSET);
            if first.is_none() && (index != 0 || op != OP_LLVM_ARG) {
                first = Some(op);
            }
        }
        facts.entry_value = !other_arg && first == Some(OP_LLVM_ENTRY_VALUE);
        facts
    }
}
