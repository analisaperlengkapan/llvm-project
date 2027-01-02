//! The checks of `Verifier::visitInstruction` for the metadata attached to an
//! instruction, ported from `llvm/lib/IR/Verifier.cpp`, and those of them
//! that functions and global variables share.
//!
//! Like C++, a failed check ends the function that made it. For the kinds
//! that `visitInstruction` checks itself, such as `!align`, that is the whole
//! instruction; the others have a `visitXxxMetadata` of their own, and the
//! next attachment is still checked.

use std::rc::Rc;

use llvm_rust_support::{Error, FastHashMap, FastHashSet};

use crate::constant::ConstKind;
use crate::function::{FuncId, Function};
use crate::inst::{CallData, CastOp, InstId, InstKind, MetadataAttachment};
use crate::intrinsic_types::Intrinsic;
use crate::module::{Metadata, MetadataId, Module};
use crate::node_operands::{
    NodeOperands, as_constant, as_integer, as_node, as_string, sign_extend,
};
use crate::ty::{FloatKind, Type, TypeId};
use crate::value::Operand;
use crate::verify::{Dump, VerifyError, push_dumps};
use crate::verify_attrs::{AttrCheckCache, called_function};
use crate::verify_debug::by_kind;
use crate::verify_tbaa::TbaaChecks;

/// A value that C++ prints after a message.
#[derive(Clone, Copy)]
enum Printed {
    /// What has the metadata: an instruction, a function or a variable.
    Subject,
    Value(Dump),
}

/// A failed check: its message and the values after it. It can be kept and
/// reported again for the next user of the same metadata.
#[derive(Clone)]
pub(crate) struct Failure {
    message: &'static str,
    values: Vec<Printed>,
}

impl Failure {
    /// A message with no value after it.
    fn bare(message: &'static str) -> Self {
        Self {
            message,
            values: Vec::new(),
        }
    }

    /// A message about what has the metadata.
    pub(crate) fn subject(message: &'static str) -> Self {
        Self {
            message,
            values: vec![Printed::Subject],
        }
    }

    /// A message about a metadata node.
    pub(crate) fn node(message: &'static str, node: MetadataId) -> Self {
        Self::bare(message).and(Dump::Metadata(node))
    }

    pub(crate) fn subject_and_node(message: &'static str, node: MetadataId) -> Self {
        Self::subject(message).and(Dump::Metadata(node))
    }

    pub(crate) fn and(mut self, value: Dump) -> Self {
        self.values.push(Printed::Value(value));
        self
    }

    /// The error, for what has the metadata; the module has none to print.
    pub(crate) fn error(&self, subject: Option<Dump>) -> VerifyError {
        let values = self.values.iter().filter_map(|value| match value {
            Printed::Subject => subject,
            Printed::Value(value) => Some(*value),
        });
        let mut error = Error::verify(self.message);
        push_dumps(&mut error, &values.collect::<Vec<_>>());
        error
    }
}

pub(crate) type Checked = Result<(), Failure>;

fn ensure(holds: bool, failure: impl FnOnce() -> Failure) -> Checked {
    if holds { Ok(()) } else { Err(failure()) }
}

pub(crate) fn ensure_subject(holds: bool, message: &'static str) -> Checked {
    ensure(holds, || Failure::subject(message))
}

/// A message about what has the metadata, and about the node.
pub(crate) fn ensure_both(holds: bool, message: &'static str, node: MetadataId) -> Checked {
    ensure(holds, || Failure::subject_and_node(message, node))
}

fn ensure_node(holds: bool, message: &'static str, node: MetadataId) -> Checked {
    ensure(holds, || Failure::node(message, node))
}

/// `Value::MaximumAlignment`.
pub(crate) const MAXIMUM_ALIGNMENT: u64 = 1 << 32;

/// `fcAllFlags`.
const FP_CLASS_ALL: u128 = 0x3ff;

/// An instruction whose metadata is checked.
pub(crate) struct Site<'a> {
    pub function_id: FuncId,
    pub function: &'a Function,
    pub inst: InstId,
    /// The type of its value, if it has one.
    pub result_ty: Option<TypeId>,
}

impl<'a> Site<'a> {
    fn kind(&self) -> &'a InstKind {
        &self.function.insts[self.inst].kind
    }

    /// The call of a call, an invoke or a callbr: a `CallBase`.
    fn call(&self) -> Option<&'a CallData> {
        match self.kind() {
            InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. } => Some(data),
            _ => None,
        }
    }

    fn is_load_or_phi(&self) -> bool {
        matches!(self.kind(), InstKind::Load { .. } | InstKind::Phi { .. })
    }

    fn is_inttoptr(&self) -> bool {
        let op = CastOp::IntToPtr;
        matches!(self.kind(), InstKind::Cast { op: cast, .. } if *cast == op)
    }

    fn has_pointer_result(&self, module: &Module) -> bool {
        self.result_ty
            .is_some_and(|ty| matches!(module.types.get(ty), Type::Pointer(_)))
    }
}

/// A check whose result depends only on the node.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NodeCheck {
    AccessGroup,
    Annotation,
    CacheHint,
    CalleeType,
    CallStack,
    MemProf,
    ScopeList,
}

/// The checks of metadata attachments, and what they have found out. Many
/// instructions can share a node with many operands, so the checks that read
/// all of them keep their result.
#[derive(Default)]
pub(crate) struct MetadataChecks {
    pub(crate) tbaa: TbaaChecks,
    pub(crate) ranges: RangeChecks,
    nodes: FastHashMap<(NodeCheck, MetadataId), Rc<[Failure]>>,
    attributes: AttrCheckCache,
}

impl MetadataChecks {
    /// The attachments of an instruction, other than `!dbg`.
    pub(crate) fn visit_instruction(
        &mut self,
        module: &Module,
        site: &Site<'_>,
        attachments: &[MetadataAttachment],
        errors: &mut Vec<VerifyError>,
    ) {
        let mut failures = Vec::new();
        // visitInvokeInst visits it as a call and as a terminator.
        let visits = match site.kind() {
            InstKind::Invoke { .. } => 2,
            _ => 1,
        };
        for _ in 0..visits {
            for attachment in by_kind(attachments).iter() {
                let kind = attachment.kind.as_str();
                let result = self.visit(module, site, kind, attachment.node, &mut failures);
                if let Err(failure) = result {
                    failures.push(failure);
                    break;
                }
            }
        }
        let subject = Some(Dump::Inst(site.function_id, site.inst, None));
        errors.extend(failures.iter().map(|failure| failure.error(subject)));
    }

    /// One attachment: an error that ends the instruction, and in `failures`
    /// the others.
    fn visit(
        &mut self,
        module: &Module,
        site: &Site<'_>,
        kind: &str,
        node: MetadataId,
        failures: &mut Vec<Failure>,
    ) -> Checked {
        let Some(operands) = NodeOperands::of(module, node) else {
            return Ok(());
        };
        let inst = site.kind();
        match kind {
            "fpmath" => return fpmath(module, site, &operands),
            "range" => {
                let is_allowed = matches!(
                    inst,
                    InstKind::Load { .. }
                        | InstKind::Call { .. }
                        | InstKind::Invoke { .. }
                        | InstKind::Phi { .. }
                );
                ensure_subject(
                    is_allowed,
                    "Ranges are only for loads, calls, invokes and phi nodes!",
                )?;
                let bits = site.result_ty.and_then(|ty| scalar_int_bits(module, ty));
                failures.extend(self.ranges.failure(module, node, RangeLike::Range(bits)));
            }
            "nofpclass" => {
                ensure_subject(
                    site.is_load_or_phi(),
                    "nofpclass is only for loads and phi nodes",
                )?;
                failures.extend(nofpclass(module, site, node, &operands).err());
            }
            "noalias.addrspace" => {
                let is_allowed = matches!(
                    inst,
                    InstKind::Load { .. }
                        | InstKind::Store { .. }
                        | InstKind::AtomicRmw { .. }
                        | InstKind::CmpXchg { .. }
                        | InstKind::Call { .. }
                );
                ensure_subject(
                    is_allowed,
                    "noalias.addrspace are only for memory operations!",
                )?;
                failures.extend(
                    self.ranges
                        .failure(module, node, RangeLike::NoaliasAddrspace),
                );
            }
            "nonnull" => {
                ensure_subject(
                    site.has_pointer_result(module),
                    "nonnull applies only to pointer types",
                )?;
                ensure_subject(
                    site.is_load_or_phi(),
                    "nonnull applies only to load instructions or phi nodes, use attributes for \
                     calls or invokes",
                )?;
                return ensure_subject(operands.is_empty(), "nonnull metadata must be empty");
            }
            "noundef" => {
                ensure_subject(
                    site.is_load_or_phi(),
                    "noundef applies only to load instructions or phi nodes",
                )?;
                return ensure_subject(operands.is_empty(), "noundef metadata must be empty");
            }
            "dereferenceable" | "dereferenceable_or_null" => {
                failures.extend(dereferenceable(module, site, &operands).err());
            }
            "nofreeobj" => failures.extend(nofreeobj(module, site, &operands).err()),
            "tbaa" => {
                self.tbaa.visit_tag(module, Some(inst), node, failures);
            }
            "tbaa.struct" => {
                self.tbaa.visit_struct(module, inst, node, failures);
            }
            "alias.scope" | "noalias" => {
                failures.extend_from_slice(&self.node(module, NodeCheck::ScopeList, node));
            }
            "llvm.access.group" => {
                failures.extend_from_slice(&self.node(module, NodeCheck::AccessGroup, node));
            }
            "align" => return align(module, site, &operands),
            "memprof" => self.memprof(module, site, node, failures),
            "callsite" => {
                if site.call().is_some() {
                    failures.extend_from_slice(&self.node(module, NodeCheck::CallStack, node));
                } else {
                    failures.push(Failure::subject(
                        "!callsite metadata should only exist on calls",
                    ));
                }
            }
            "callee_type" => {
                if site.call().is_some() {
                    failures.extend_from_slice(&self.node(module, NodeCheck::CalleeType, node));
                } else {
                    failures.push(Failure::subject(
                        "!callee_type metadata should only exist on calls",
                    ));
                }
            }
            "annotation" => {
                failures.extend_from_slice(&self.node(module, NodeCheck::Annotation, node));
            }
            "mem.cache_hint" => {
                failures.extend(self.mem_cache_hint(module, site, node, &operands).err());
            }
            "amdgpu.expected.active.lanes" => {
                return amdgpu_operand(
                    module,
                    node,
                    &operands,
                    "!amdgpu.expected.active.lanes must have exactly one operand",
                    "!amdgpu.expected.active.lanes operand must be an i32 constant",
                )
                .map(|_| ());
            }
            "amdgpu.cfs" => {
                let value = amdgpu_operand(
                    module,
                    node,
                    &operands,
                    "!amdgpu.cfs must have exactly one operand",
                    "!amdgpu.cfs operand must be an i32 constant",
                )?;
                return ensure(value <= 3, || {
                    let message = "!amdgpu.cfs operand must be in the range [0, 3]";
                    Failure::subject_and_node(message, node)
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// `visitAnnotationMetadata` for a function.
    pub(crate) fn visit_function_annotations(
        &mut self,
        module: &Module,
        function: &Function,
        errors: &mut Vec<VerifyError>,
    ) {
        for attachment in function.metadata() {
            if attachment.kind == "annotation" {
                let failures = self.node(module, NodeCheck::Annotation, attachment.node);
                errors.extend(failures.iter().map(|failure| failure.error(None)));
            }
        }
    }

    /// `visitAliasScopeListMetadata` for the list of a scope declaration.
    pub(crate) fn visit_scope_list(
        &mut self,
        module: &Module,
        list: MetadataId,
        errors: &mut Vec<VerifyError>,
    ) {
        let failures = self.node(module, NodeCheck::ScopeList, list);
        errors.extend(failures.iter().map(|failure| failure.error(None)));
    }

    /// The failures of a check that only reads the node.
    fn node(&mut self, module: &Module, check: NodeCheck, node: MetadataId) -> Rc<[Failure]> {
        if let Some(known) = self.nodes.get(&(check, node)) {
            return Rc::clone(known);
        }
        let mut failures = Vec::new();
        if let Some(operands) = NodeOperands::of(module, node) {
            let result = match check {
                NodeCheck::AccessGroup => access_group(module, node, &operands),
                NodeCheck::Annotation => annotation(module, node, &operands),
                NodeCheck::CacheHint => cache_hint(module, node, &operands),
                NodeCheck::CalleeType => callee_type(module, &operands),
                NodeCheck::CallStack => call_stack(module, node, &operands),
                NodeCheck::MemProf => self.memprof_blocks(module, node, &operands, &mut failures),
                NodeCheck::ScopeList => scope_list(module, node, &operands, &mut failures),
            };
            failures.extend(result.err());
        }
        let failures: Rc<[Failure]> = failures.into();
        self.nodes.insert((check, node), Rc::clone(&failures));
        failures
    }

    /// `visitMemProfMetadata`.
    fn memprof(
        &mut self,
        module: &Module,
        site: &Site<'_>,
        node: MetadataId,
        failures: &mut Vec<Failure>,
    ) {
        if site.call().is_none() {
            failures.push(Failure::subject(
                "!memprof metadata should only exist on calls",
            ));
            return;
        }
        let attachments = site
            .function
            .inst_metadata
            .metadata_other_than_dbg(site.inst);
        if !attachments.iter().any(|entry| entry.kind == "callsite") {
            let message = "!memprof metadata requires !callsite metadata";
            failures.push(Failure::subject_and_node(message, node));
            return;
        }
        failures.extend_from_slice(&self.node(module, NodeCheck::MemProf, node));
    }

    /// The `MemInfoBlock`s of a `!memprof`. An invalid call stack does not
    /// end the check.
    fn memprof_blocks(
        &mut self,
        module: &Module,
        node: MetadataId,
        operands: &NodeOperands<'_>,
        failures: &mut Vec<Failure>,
    ) -> Checked {
        ensure_node(
            !operands.is_empty(),
            "!memprof annotations should have at least 1 metadata operand (MemInfoBlock)",
            node,
        )?;
        for block in operands.iter() {
            // C++ takes an operand that is no node for one, and crashes
            // (divergence D-0059).
            let too_few = "Each !memprof MemInfoBlock should have at least 2 operands";
            let Some(block) = as_node(module, block) else {
                return Err(Failure::node(too_few, node));
            };
            let Some(parts) = NodeOperands::of(module, block) else {
                continue;
            };
            ensure_node(parts.len() >= 2, too_few, block)?;
            ensure_node(
                parts.get(0).is_some(),
                "!memprof MemInfoBlock first operand should not be null",
                block,
            )?;
            let Some(stack) = as_node(module, parts.get(0)) else {
                let message = "!memprof MemInfoBlock first operand should be an MDNode";
                return Err(Failure::node(message, block));
            };
            failures.extend_from_slice(&self.node(module, NodeCheck::CallStack, stack));
            ensure_node(
                as_string(module, parts.get(1)).is_some(),
                "!memprof MemInfoBlock second operand should be an MDString",
                block,
            )?;
            for pair in parts.iter().skip(2) {
                let pair = as_node(module, pair).and_then(|id| NodeOperands::of(module, id));
                let Some(pair) = pair else {
                    let message = "Not all !memprof MemInfoBlock operands 2 to N are MDNode";
                    return Err(Failure::node(message, block));
                };
                ensure_node(
                    pair.len() == 2,
                    "Not all !memprof MemInfoBlock operands 2 to N are MDNode with 2 operands",
                    block,
                )?;
                ensure_node(
                    pair.iter().all(|part| as_integer(module, part).is_some()),
                    "Not all !memprof MemInfoBlock operands 2 to N are MDNode with ConstantInt \
                     operands",
                    block,
                )?;
            }
        }
        Ok(())
    }

    /// `visitMemCacheHintMetadata`.
    fn mem_cache_hint(
        &mut self,
        module: &Module,
        site: &Site<'_>,
        node: MetadataId,
        operands: &NodeOperands<'_>,
    ) -> Checked {
        ensure_subject(
            self.accesses_memory(module, site),
            "!mem.cache_hint is only valid on memory operations",
        )?;
        ensure_node(
            operands.len().is_multiple_of(2),
            "!mem.cache_hint must have even number of operands (operand_no, hint_node pairs)",
            node,
        )?;
        if let Some(data) = site.call() {
            let is_intrinsic = called_function(module, data)
                .is_some_and(|callee| Intrinsic::lookup(module.name(callee.name)).is_some());
            ensure_subject(
                is_intrinsic,
                "!mem.cache_hint is not supported on non-intrinsic calls",
            )?;
        }
        let types = operand_types(site);
        // They increase, so there are no more than the instruction has.
        let mut seen: Vec<usize> = Vec::new();
        for index in (0..operands.len()).step_by(2) {
            const ALTERNATE: &str = "!mem.cache_hint must alternate between i32 operand numbers \
                                     and metadata hint nodes";
            let Some((bits, value)) = as_integer(module, operands.get(index)) else {
                return Err(Failure::node(ALTERNATE, node));
            };
            ensure_node(
                sign_extend(bits, value) >= 0,
                "!mem.cache_hint operand number must be non-negative",
                node,
            )?;
            let number = usize::try_from(value).unwrap_or(usize::MAX);
            let Some(ty) = types.get(number) else {
                let message = "!mem.cache_hint operand number is out of range";
                return Err(Failure::subject(message));
            };
            ensure_subject(
                ty.is_some_and(|ty| is_pointer_or_pointer_vector(module, ty)),
                "!mem.cache_hint operand number must refer to a pointer operand",
            )?;
            ensure_node(
                seen.binary_search(&number).is_err(),
                "!mem.cache_hint contains duplicate operand number",
                node,
            )?;
            ensure_node(
                seen.last().is_none_or(|last| number > *last),
                "!mem.cache_hint operand numbers must be in increasing order",
                node,
            )?;
            seen.push(number);
            let Some(hint) = as_node(module, operands.get(index + 1)) else {
                return Err(Failure::node(ALTERNATE, node));
            };
            if let Some(failure) = self.node(module, NodeCheck::CacheHint, hint).first() {
                return Err(failure.clone());
            }
        }
        Ok(())
    }

    /// `Instruction::mayReadOrWriteMemory`.
    fn accesses_memory(&mut self, module: &Module, site: &Site<'_>) -> bool {
        match site.kind() {
            InstKind::VaArg { .. }
            | InstKind::Load { .. }
            | InstKind::Store { .. }
            | InstKind::Fence { .. }
            | InstKind::CmpXchg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::CatchPad { .. }
            | InstKind::CatchRet { .. } => true,
            _ => site
                .call()
                .is_some_and(|data| self.attributes.call_memory(module, data).accesses_any()),
        }
    }
}

/// The types of the operands that `!mem.cache_hint` counts: the arguments of
/// a call, or else the operands in C++'s order. A block has no type here.
fn operand_types(site: &Site<'_>) -> Vec<Option<TypeId>> {
    let types = |operands: &[Operand]| operands.iter().map(|operand| Some(operand.ty)).collect();
    if let Some(data) = site.call() {
        return types(&data.args);
    }
    match site.kind() {
        // The pad is the last operand.
        InstKind::CatchPad { args, .. } => {
            let mut types: Vec<_> = types(args);
            types.push(None);
            types
        }
        InstKind::CatchRet { .. } => vec![None, None],
        kind => {
            let mut types = Vec::new();
            crate::module::for_each_operand(kind, |operand| types.push(Some(operand.ty)));
            types
        }
    }
}

/// What a range-like metadata is for, with the width that its bounds need:
/// `verifyRangeLikeMetadata`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RangeLike {
    /// `!range` on a value with an integer type of this width, or with
    /// another type.
    Range(Option<u32>),
    NoaliasAddrspace,
    AbsoluteSymbol(u32),
}

/// The results of `verifyRangeLikeMetadata`.
#[derive(Default)]
pub(crate) struct RangeChecks(FastHashMap<(MetadataId, RangeLike), Option<Failure>>);

impl RangeChecks {
    pub(crate) fn failure(
        &mut self,
        module: &Module,
        node: MetadataId,
        kind: RangeLike,
    ) -> Option<Failure> {
        let known = self.0.entry((node, kind));
        known
            .or_insert_with(|| {
                let operands = NodeOperands::of(module, node)?;
                range_like(module, node, &operands, kind).err()
            })
            .clone()
    }
}

/// A `ConstantRange`: equal bounds are the full set at the maximum value and
/// the empty one at zero.
#[derive(Clone, Copy)]
struct Range {
    low: u128,
    high: u128,
}

impl Range {
    fn is_empty(self) -> bool {
        self.low == self.high && self.low == 0
    }

    fn is_full(self) -> bool {
        self.low == self.high && self.low != 0
    }

    fn contains(self, value: u128) -> bool {
        if self.low < self.high {
            self.low <= value && value < self.high
        } else {
            self.is_full() || self.low != self.high && (value >= self.low || value < self.high)
        }
    }

    fn overlaps(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && (self.contains(other.low) || other.contains(self.low))
    }

    fn is_contiguous(self, other: Self) -> bool {
        self.high == other.low || self.low == other.high
    }
}

const OVERLAPPING: &str = "Intervals are overlapping";
const CONTIGUOUS: &str = "Intervals are contiguous";

fn range_like(
    module: &Module,
    node: MetadataId,
    operands: &NodeOperands<'_>,
    kind: RangeLike,
) -> Checked {
    ensure_node(operands.len().is_multiple_of(2), "Unfinished range!", node)?;
    ensure_node(
        !operands.is_empty(),
        "It should have at least one range!",
        node,
    )?;
    let count = operands.len() / 2;
    let mut first = None;
    let mut last = None;
    for index in 0..count {
        // C++ prints the constant that is not there.
        let Some((bits, low)) = as_integer(module, operands.get(2 * index)) else {
            return Err(Failure::bare("The lower limit must be an integer!"));
        };
        let Some((high_bits, high)) = as_integer(module, operands.get(2 * index + 1)) else {
            return Err(Failure::bare("The upper limit must be an integer!"));
        };
        ensure_subject(bits == high_bits, "Range pair types must match!")?;
        match kind {
            RangeLike::NoaliasAddrspace => {
                ensure_subject(bits == 32, "noalias.addrspace type must be i32!")?;
            }
            RangeLike::Range(wanted) => ensure_subject(
                wanted == Some(bits),
                "Range types must match instruction type!",
            )?,
            RangeLike::AbsoluteSymbol(wanted) => {
                ensure_subject(wanted == bits, "Range types must match instruction type!")?;
            }
        }
        let max = if bits < 128 {
            (1 << bits) - 1
        } else {
            u128::MAX
        };
        ensure_subject(
            low != high || low == 0 || low == max,
            "The upper and lower limits cannot be the same value",
        )?;
        let range = Range { low, high };
        let may_be_full = matches!(kind, RangeLike::AbsoluteSymbol(_));
        ensure_node(
            !range.is_empty() && (may_be_full || !range.is_full()),
            "Range must not be empty!",
            node,
        )?;
        if let Some(last) = last {
            ensure_node(!range.overlaps(last), OVERLAPPING, node)?;
            ensure_node(
                sign_extend(bits, low) > sign_extend(bits, last.low),
                "Intervals are not in order",
                node,
            )?;
            ensure_node(!range.is_contiguous(last), CONTIGUOUS, node)?;
        }
        last = Some(range);
        first.get_or_insert(range);
    }
    if count > 2
        && let (Some(first), Some(last)) = (first, last)
    {
        ensure_node(!first.overlaps(last), OVERLAPPING, node)?;
        ensure_node(!first.is_contiguous(last), CONTIGUOUS, node)?;
    }
    Ok(())
}

/// The width of an integer type, or of the elements of a vector.
fn scalar_int_bits(module: &Module, ty: TypeId) -> Option<u32> {
    let scalar = match module.types.get(ty) {
        Type::Vector { elem, .. } => module.types.get(*elem),
        other => other,
    };
    match scalar {
        Type::Int(bits) => Some(*bits),
        _ => None,
    }
}

fn is_pointer_or_pointer_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Pointer(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Pointer(_)),
        _ => false,
    }
}

/// `FPMathOperator::isSupportedFloatingPointType`: a floating-point type, a
/// vector of one, arrays of these, or a literal struct with elements of one
/// of these types.
fn is_supported_floating_point(module: &Module, ty: TypeId) -> bool {
    let mut ty = ty;
    if let Type::Struct { fields, name, .. } = module.types.get(ty) {
        match fields.as_slice() {
            [first, rest @ ..] if name.is_none() && rest.iter().all(|field| field == first) => {
                ty = *first;
            }
            _ => return false,
        }
    } else {
        while let Type::Array { elem, .. } = module.types.get(ty) {
            ty = *elem;
        }
    }
    match module.types.get(ty) {
        Type::Float(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Float(_)),
        _ => false,
    }
}

fn fpmath(module: &Module, site: &Site<'_>, operands: &NodeOperands<'_>) -> Checked {
    ensure_subject(
        site.result_ty
            .is_some_and(|ty| is_supported_floating_point(module, ty)),
        "fpmath requires a floating point result!",
    )?;
    ensure_subject(operands.len() == 1, "fpmath takes one operand!")?;
    let constant = as_constant(module, operands.get(0)).and_then(|(ty, value)| {
        let Type::Float(kind) = module.types.get(ty) else {
            return None;
        };
        match module.constant(value).kind {
            ConstKind::Float(bits) => Some((*kind, bits)),
            ConstKind::Float128(_) | ConstKind::ZeroInitializer => Some((*kind, 0)),
            _ => None,
        }
    });
    let Some((kind, bits)) = constant else {
        return Err(Failure::subject("invalid fpmath accuracy!"));
    };
    ensure_subject(
        kind == FloatKind::Float,
        "fpmath accuracy must have float type",
    )?;
    let accuracy = f32::from_bits(bits as u32);
    ensure_subject(
        accuracy.is_finite() && accuracy > 0.0,
        "fpmath accuracy not a positive number!",
    )
}

/// The value of an operand that must be an `i64`.
fn i64_operand(module: &Module, operands: &NodeOperands<'_>) -> Option<u128> {
    match as_integer(module, operands.get(0)) {
        Some((64, value)) => Some(value),
        _ => None,
    }
}

fn align(module: &Module, site: &Site<'_>, operands: &NodeOperands<'_>) -> Checked {
    ensure_subject(
        site.has_pointer_result(module),
        "align applies only to pointer types",
    )?;
    ensure_subject(
        site.is_load_or_phi(),
        "align applies only to load instructions or phi nodes, use attributes for calls or \
         invokes",
    )?;
    ensure_subject(operands.len() == 1, "align takes one operand!")?;
    let Some(value) = i64_operand(module, operands) else {
        return Err(Failure::subject("align metadata value must be an i64!"));
    };
    ensure_subject(
        value.is_power_of_two(),
        "align metadata value must be a power of 2!",
    )?;
    ensure_subject(
        value <= u128::from(MAXIMUM_ALIGNMENT),
        "alignment is larger that implementation defined limit",
    )
}

/// `visitDereferenceableMetadata`.
fn dereferenceable(module: &Module, site: &Site<'_>, operands: &NodeOperands<'_>) -> Checked {
    ensure_subject(
        site.has_pointer_result(module),
        "dereferenceable, dereferenceable_or_null apply only to pointer types",
    )?;
    ensure_subject(
        site.is_load_or_phi() || site.is_inttoptr(),
        "dereferenceable, dereferenceable_or_null apply only to load and inttoptr instructions, \
         use attributes for calls or invokes",
    )?;
    ensure_subject(
        operands.len() == 1,
        "dereferenceable, dereferenceable_or_null take one operand!",
    )?;
    ensure_subject(
        i64_operand(module, operands).is_some(),
        "dereferenceable, dereferenceable_or_null metadata value must be an i64!",
    )
}

/// `visitNoFreeObjMetadata`.
fn nofreeobj(module: &Module, site: &Site<'_>, operands: &NodeOperands<'_>) -> Checked {
    ensure_subject(
        site.has_pointer_result(module),
        "nofreeobj applies only to pointer types",
    )?;
    ensure_subject(
        site.is_inttoptr(),
        "nofreeobj applies only to inttoptr instruction",
    )?;
    ensure_subject(operands.is_empty(), "nofreeobj metadata must be empty")
}

/// `visitNoFPClassMetadata`.
fn nofpclass(
    module: &Module,
    site: &Site<'_>,
    node: MetadataId,
    operands: &NodeOperands<'_>,
) -> Checked {
    ensure_subject(
        site.result_ty
            .is_some_and(|ty| is_supported_floating_point(module, ty)),
        "nofpclass only applies to floating-point typed loads",
    )?;
    ensure_node(
        operands.len() == 1,
        "nofpclass must have exactly one entry",
        node,
    )?;
    let Some((32, mask)) = as_integer(module, operands.get(0)) else {
        let message = "nofpclass entry must be a constant i32";
        return Err(Failure::node(message, node));
    };
    let node_and_subject = |message| {
        let mut failure = Failure::node(message, node);
        failure.values.push(Printed::Subject);
        failure
    };
    ensure(mask != 0, || {
        node_and_subject("'nofpclass' must have at least one test bit set")
    })?;
    ensure(mask & !FP_CLASS_ALL == 0, || {
        node_and_subject("Invalid value for 'nofpclass' test mask")
    })
}

fn is_distinct(module: &Module, node: MetadataId) -> bool {
    match module.metadata(node) {
        Metadata::Node { distinct, .. } | Metadata::Location { distinct, .. } => *distinct,
        Metadata::Debug(node) => node.distinct,
        _ => false,
    }
}

/// `visitAccessGroupMetadata`.
fn access_group(module: &Module, node: MetadataId, operands: &NodeOperands<'_>) -> Checked {
    if operands.is_empty() {
        return ensure_node(
            is_distinct(module, node),
            "Access scope must be 'distinct'",
            node,
        );
    }
    for scope in operands.iter() {
        let Some(scope) = as_node(module, scope) else {
            let message = "Access scope list must consist of MDNodes";
            return Err(Failure::node(message, node));
        };
        let is_empty = NodeOperands::of(module, scope).is_some_and(|inner| inner.is_empty());
        ensure_node(
            is_empty && is_distinct(module, scope),
            "Access scope list contains invalid access scope",
            node,
        )?;
    }
    Ok(())
}

/// `visitAliasScopeListMetadata`. An invalid scope does not end it.
fn scope_list(
    module: &Module,
    node: MetadataId,
    operands: &NodeOperands<'_>,
    failures: &mut Vec<Failure>,
) -> Checked {
    for scope in operands.iter() {
        let Some(scope) = as_node(module, scope) else {
            return Err(Failure::node("scope list must consist of MDNodes", node));
        };
        failures.extend(alias_scope(module, scope).err());
    }
    Ok(())
}

/// `visitAliasScopeMetadata`.
fn alias_scope(module: &Module, scope: MetadataId) -> Checked {
    let Some(operands) = NodeOperands::of(module, scope) else {
        return Ok(());
    };
    let is_name = |operand: Option<MetadataId>, node: MetadataId| {
        operand == Some(node) || as_string(module, operand).is_some()
    };
    ensure_node(
        matches!(operands.len(), 2 | 3),
        "scope must have two or three operands",
        scope,
    )?;
    ensure_node(
        is_name(operands.get(0), scope),
        "first scope operand must be self-referential or string",
        scope,
    )?;
    ensure_node(
        operands.len() == 2 || as_string(module, operands.get(2)).is_some(),
        "third scope operand must be string (if used)",
        scope,
    )?;
    let domain = as_node(module, operands.get(1));
    let Some((domain, operands)) =
        domain.and_then(|domain| Some((domain, NodeOperands::of(module, domain)?)))
    else {
        return Err(Failure::node("second scope operand must be MDNode", scope));
    };
    ensure_node(
        matches!(operands.len(), 2 | 3),
        "domain must have two or three operands",
        domain,
    )?;
    ensure_node(
        is_name(operands.get(0), domain),
        "first domain operand must be self-referential or string",
        domain,
    )?;
    ensure_node(
        matches!(as_integer(module, operands.get(1)), Some((1, _))),
        "second domain operand must be an i1 constant",
        domain,
    )?;
    ensure_node(
        operands.len() == 2 || as_string(module, operands.get(2)).is_some(),
        "third domain operand must be string (if used)",
        domain,
    )
}

/// `visitCallStackMetadata`.
fn call_stack(module: &Module, node: MetadataId, operands: &NodeOperands<'_>) -> Checked {
    ensure_node(
        !operands.is_empty(),
        "call stack metadata should have at least 1 operand",
        node,
    )?;
    for operand in operands.iter() {
        ensure(as_integer(module, operand).is_some(), || {
            about_operand(
                "call stack metadata operand should be constant integer",
                operand,
            )
        })?;
    }
    Ok(())
}

/// A message about an operand, which is not printed when it is null.
fn about_operand(message: &'static str, operand: Option<MetadataId>) -> Failure {
    match operand {
        Some(operand) => Failure::node(message, operand),
        None => Failure::bare(message),
    }
}

/// `visitCalleeTypeMetadata`.
fn callee_type(module: &Module, operands: &NodeOperands<'_>) -> Checked {
    for operand in operands.iter() {
        let callgraph = as_node(module, operand).and_then(|id| NodeOperands::of(module, id));
        let Some(callgraph) = callgraph else {
            return Err(about_operand(
                "The callee_type metadata must be a list of callgraph metadata nodes",
                operand,
            ));
        };
        ensure(callgraph.len() == 1, || {
            about_operand(
                "Well-formed callgraph metadata must contain exactly one operand",
                operand,
            )
        })?;
        ensure(as_string(module, callgraph.get(0)).is_some(), || {
            about_operand(
                "The operand of callgraph metadata for functions must be an MDString",
                operand,
            )
        })?;
    }
    Ok(())
}

/// `visitAnnotationMetadata`.
fn annotation(module: &Module, node: MetadataId, operands: &NodeOperands<'_>) -> Checked {
    let is_tuple = |node: MetadataId| matches!(module.metadata(node), Metadata::Node { .. });
    ensure(is_tuple(node), || {
        Failure::bare("annotation must be a tuple")
    })?;
    ensure(!operands.is_empty(), || {
        Failure::bare("annotation must have at least one operand")
    })?;
    for operand in operands.iter() {
        let strings = operand
            .filter(|&operand| is_tuple(operand))
            .and_then(|operand| NodeOperands::of(module, operand))
            .is_some_and(|inner| inner.iter().all(|entry| as_string(module, entry).is_some()));
        ensure(strings || as_string(module, operand).is_some(), || {
            Failure::bare("operands must be a string or a tuple of strings")
        })?;
    }
    Ok(())
}

/// A hint node of a `!mem.cache_hint`: pairs of a key and a value.
fn cache_hint(module: &Module, node: MetadataId, operands: &NodeOperands<'_>) -> Checked {
    ensure_node(
        operands.len().is_multiple_of(2),
        "!mem.cache_hint hint node must have even number of operands (key-value pairs)",
        node,
    )?;
    let mut keys = FastHashSet::default();
    for index in (0..operands.len()).step_by(2) {
        let Some(key) = as_string(module, operands.get(index)) else {
            let message = "!mem.cache_hint key must be a string";
            return Err(Failure::node(message, node));
        };
        ensure_node(
            keys.insert(key),
            "!mem.cache_hint hint node contains duplicate key",
            node,
        )?;
        let value = operands.get(index + 1);
        ensure_node(
            as_string(module, value).is_some() || as_integer(module, value).is_some(),
            "!mem.cache_hint value must be a string or integer",
            node,
        )?;
    }
    Ok(())
}

/// The `i32` that the metadata of an AMDGPU instruction holds.
fn amdgpu_operand(
    module: &Module,
    node: MetadataId,
    operands: &NodeOperands<'_>,
    count: &'static str,
    constant: &'static str,
) -> Result<u128, Failure> {
    ensure(operands.len() == 1, || {
        Failure::subject_and_node(count, node)
    })?;
    match as_integer(module, operands.get(0)) {
        Some((32, value)) => Ok(value),
        _ => Err(Failure::subject_and_node(constant, node)),
    }
}
