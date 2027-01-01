//! The per-kind metadata checks of `Verifier::visitInstruction`, ported from
//! `llvm/lib/IR/Verifier.cpp`. The messages are those of C++ llvm-as.

use llvm_rust_support::{Error, FastHashSet};

use crate::constant::ConstKind;
use crate::function::FuncId;
use crate::inst::InstId;
use crate::inst::{CastOp, InstKind, Instruction, MetadataAttachment};
use crate::intrinsic_types::Intrinsic;
use crate::module::{Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::{FloatKind, Type, TypeId};
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, metadata_constant, metadata_string, push_dumps};

/// Nodes that a shared attachment points at reach the per-instruction checks
/// once: a wide node is walked once, not once per instruction that uses it.
#[derive(Default)]
pub(crate) struct MetadataCheckCache {
    tbaa_struct_ok: FastHashSet<MetadataId>,
}

impl MetadataCheckCache {
    fn tbaa_struct_ok(&self, node: MetadataId) -> bool {
        self.tbaa_struct_ok.contains(&node)
    }

    fn record_tbaa_struct_ok(&mut self, node: MetadataId) {
        self.tbaa_struct_ok.insert(node);
    }
}

/// `Value::MaximumAlignment`.
const MAXIMUM_ALIGNMENT: u128 = 1 << 32;

/// `fcAllFlags`.
const FP_CLASS_ALL: u128 = 0x3ff;

pub(crate) fn verify_instruction_metadata(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    attachments: &[MetadataAttachment],
    checked: &mut MetadataCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    for attachment in attachments {
        let node = attachment.node;
        match attachment.kind.as_str() {
            "fpmath" => fpmath(module, func_id, inst_id, result_ty, node, errors),
            "range" => range_metadata(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "noalias.addrspace" => {
                noalias_addrspace(module, func_id, inst_id, instruction, node, errors)
            }
            "nonnull" => nonnull(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "noundef" => noundef(module, func_id, inst_id, instruction, node, errors),
            "align" => align(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "dereferenceable" | "dereferenceable_or_null" => dereferenceable(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "nofreeobj" => nofreeobj(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "nofpclass" => nofpclass(
                module,
                func_id,
                inst_id,
                instruction,
                result_ty,
                node,
                errors,
            ),
            "llvm.access.group" => access_group(module, node, errors),
            "callee_type" => callee_type(module, func_id, inst_id, instruction, node, errors),
            "annotation" => annotation(module, node, errors),
            "tbaa" => tbaa(module, func_id, inst_id, instruction, node, errors),
            "tbaa.struct" => tbaa_struct(module, func_id, inst_id, node, checked, errors),
            "memprof" => memprof(module, func_id, inst_id, instruction, node, errors),
            "callsite" => callsite(module, func_id, inst_id, instruction, node, errors),
            "mem.cache_hint" => mem_cache_hint(module, func_id, inst_id, instruction, node, errors),
            "amdgpu.cfs" => amdgpu_cfs(module, func_id, inst_id, node, errors),
            "amdgpu.expected.active.lanes" => {
                amdgpu_expected_active_lanes(module, func_id, inst_id, node, errors)
            }
            _ => {}
        }
    }
}

/// `Verifier::visitAnnotationMetadata`, also called for function attachments.
pub(crate) fn verify_function_annotation(
    module: &Module,
    attachments: &[MetadataAttachment],
    errors: &mut Vec<VerifyError>,
) {
    for attachment in attachments {
        if attachment.kind == "annotation" {
            annotation(module, attachment.node, errors);
        }
    }
}

fn fail_inst(
    errors: &mut Vec<VerifyError>,
    func_id: FuncId,
    inst_id: InstId,
    message: &'static str,
) {
    let mut error = Error::verify(message);
    push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
    errors.push(error);
}

fn fail_metadata(errors: &mut Vec<VerifyError>, node: MetadataId, message: &'static str) {
    let mut error = Error::verify(message);
    push_dumps(&mut error, &[Dump::Metadata(node)]);
    errors.push(error);
}

fn fail(errors: &mut Vec<VerifyError>, message: &'static str) {
    errors.push(Error::verify(message));
}

/// Which value `verifyRangeLikeMetadata` is checking.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeLike {
    Range,
    NoaliasAddrspace,
    AbsoluteSymbol,
}

/// What a range-like metadata error points at.
#[derive(Clone, Copy)]
pub(crate) enum RangeDump {
    Metadata,
    Value,
}

pub(crate) struct RangeError {
    pub dump: RangeDump,
    pub message: &'static str,
}

fn apint_max(bits: u32) -> u128 {
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

fn signed_gt(left: u128, right: u128, bits: u32) -> bool {
    if bits == 0 || bits >= 128 {
        return (left as i128) > (right as i128);
    }
    let sign = 1u128 << (bits - 1);
    let left_negative = left & sign != 0;
    if left_negative != (right & sign != 0) {
        return !left_negative;
    }
    left > right
}

/// `ConstantRange::contains`: equal ends mean the empty set at zero and the
/// full set at the maximum value.
fn range_contains(low: u128, high: u128, value: u128, _bits: u32) -> bool {
    if low == high {
        return low != 0;
    }
    if low < high {
        low <= value && value < high
    } else {
        value >= low || value < high
    }
}

fn range_full(low: u128, high: u128) -> bool {
    low == high && low != 0
}

fn range_empty(low: u128, high: u128) -> bool {
    low == high && low == 0
}

fn ranges_overlap(a: (u128, u128), b: (u128, u128), bits: u32) -> bool {
    let (a_low, a_high) = a;
    let (b_low, b_high) = b;
    if range_empty(a_low, a_high) || range_empty(b_low, b_high) {
        return false;
    }
    if range_full(a_low, a_high) || range_full(b_low, b_high) {
        return true;
    }
    range_contains(a_low, a_high, b_low, bits) || range_contains(b_low, b_high, a_low, bits)
}

/// `Verifier::verifyRangeLikeMetadata`: the first error it would report.
pub(crate) fn range_like_error(
    module: &Module,
    node: MetadataId,
    ty_bits: u32,
    kind: RangeLike,
) -> Option<RangeError> {
    let operands = node_operands(module, node)?;
    if operands.len() % 2 != 0 {
        return Some(RangeError {
            dump: RangeDump::Metadata,
            message: "Unfinished range!",
        });
    }
    let count = operands.len() / 2;
    if count == 0 {
        return Some(RangeError {
            dump: RangeDump::Metadata,
            message: "It should have at least one range!",
        });
    }
    let mut last = None;
    let mut first = None;
    for index in 0..count {
        let Some((low_bits, low)) = integer_constant(module, &operands[2 * index]) else {
            return Some(RangeError {
                dump: RangeDump::Value,
                message: "The lower limit must be an integer!",
            });
        };
        let Some((high_bits, high)) = integer_constant(module, &operands[2 * index + 1]) else {
            return Some(RangeError {
                dump: RangeDump::Value,
                message: "The upper limit must be an integer!",
            });
        };
        if low_bits != high_bits {
            return Some(RangeError {
                dump: RangeDump::Value,
                message: "Range pair types must match!",
            });
        }
        let type_matches = match kind {
            RangeLike::NoaliasAddrspace => high_bits == 32,
            _ => high_bits == ty_bits,
        };
        if !type_matches {
            return Some(RangeError {
                dump: RangeDump::Value,
                message: if kind == RangeLike::NoaliasAddrspace {
                    "noalias.addrspace type must be i32!"
                } else {
                    "Range types must match instruction type!"
                },
            });
        }
        if low == high && low != 0 && low != apint_max(low_bits) {
            return Some(RangeError {
                dump: RangeDump::Value,
                message: "The upper and lower limits cannot be the same value",
            });
        }
        if range_empty(low, high) || (kind != RangeLike::AbsoluteSymbol && range_full(low, high)) {
            return Some(RangeError {
                dump: RangeDump::Metadata,
                message: "Range must not be empty!",
            });
        }
        if let Some((last_low, last_high)) = last {
            if ranges_overlap((low, high), (last_low, last_high), low_bits) {
                return Some(RangeError {
                    dump: RangeDump::Metadata,
                    message: "Intervals are overlapping",
                });
            }
            if !signed_gt(low, last_low, low_bits) {
                return Some(RangeError {
                    dump: RangeDump::Metadata,
                    message: "Intervals are not in order",
                });
            }
            if high == last_low || low == last_high {
                return Some(RangeError {
                    dump: RangeDump::Metadata,
                    message: "Intervals are contiguous",
                });
            }
        }
        last = Some((low, high));
        first.get_or_insert((low, high));
    }
    if count > 2
        && let (Some(first), Some(last)) = (first, last)
    {
        if ranges_overlap(first, last, ty_bits) {
            return Some(RangeError {
                dump: RangeDump::Metadata,
                message: "Intervals are overlapping",
            });
        }
        if first.1 == last.0 || first.0 == last.1 {
            return Some(RangeError {
                dump: RangeDump::Metadata,
                message: "Intervals are contiguous",
            });
        }
    }
    None
}

pub(crate) fn scalar_int_bits(module: &Module, ty: TypeId) -> Option<u32> {
    match module.types.get(ty) {
        Type::Vector { elem, .. } => module.types.get(*elem).int_bits(),
        other => other.int_bits(),
    }
}

fn push_range_error(
    func_id: FuncId,
    inst_id: InstId,
    node: MetadataId,
    dump: RangeDump,
    message: &'static str,
    errors: &mut Vec<VerifyError>,
) {
    let mut error = Error::verify(message);
    match dump {
        RangeDump::Metadata => push_dumps(&mut error, &[Dump::Metadata(node)]),
        RangeDump::Value => push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]),
    }
    errors.push(error);
}

fn range_metadata(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let allowed = matches!(
        instruction.kind,
        InstKind::Load { .. }
            | InstKind::Call { .. }
            | InstKind::Invoke { .. }
            | InstKind::Phi { .. }
    );
    if !allowed {
        push_range_error(
            func_id,
            inst_id,
            node,
            RangeDump::Value,
            "Ranges are only for loads, calls, invokes and phi nodes!",
            errors,
        );
        return;
    }
    let Some(bits) = result_ty.and_then(|ty| scalar_int_bits(module, ty)) else {
        return;
    };
    if let Some(error) = range_like_error(module, node, bits, RangeLike::Range) {
        push_range_error(func_id, inst_id, node, error.dump, error.message, errors);
    }
}

fn noalias_addrspace(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let allowed = matches!(
        instruction.kind,
        InstKind::Load { .. }
            | InstKind::Store { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::CmpXchg { .. }
            | InstKind::Call { .. }
    );
    if !allowed {
        push_range_error(
            func_id,
            inst_id,
            node,
            RangeDump::Value,
            "noalias.addrspace are only for memory operations!",
            errors,
        );
        return;
    }
    if let Some(error) = range_like_error(module, node, 0, RangeLike::NoaliasAddrspace) {
        push_range_error(func_id, inst_id, node, error.dump, error.message, errors);
    }
}

pub(crate) fn node_operands(module: &Module, id: MetadataId) -> Option<&[MetadataOperand]> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => Some(operands),
        _ => None,
    }
}

fn is_distinct(module: &Module, id: MetadataId) -> bool {
    matches!(module.metadata(id), Metadata::Node { distinct: true, .. })
}

fn is_node(module: &Module, operand: &MetadataOperand) -> Option<MetadataId> {
    let id = operand.child()?;
    matches!(
        module.metadata(id),
        Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
    )
    .then_some(id)
}

fn integer_constant(module: &Module, operand: &MetadataOperand) -> Option<(u32, u128)> {
    let (ty, value) = metadata_constant(module, operand)?;
    let bits = module.types.get(ty).int_bits()?;
    let ConstKind::Int(value) = module.constant(value).kind else {
        return None;
    };
    Some((bits, value))
}

fn is_load(instruction: &Instruction) -> bool {
    matches!(instruction.kind, InstKind::Load { .. })
}

fn is_phi(instruction: &Instruction) -> bool {
    matches!(instruction.kind, InstKind::Phi { .. })
}

fn is_inttoptr(instruction: &Instruction) -> bool {
    matches!(
        instruction.kind,
        InstKind::Cast {
            op: CastOp::IntToPtr,
            ..
        }
    )
}

fn is_call_base(instruction: &Instruction) -> bool {
    matches!(
        instruction.kind,
        InstKind::Call { .. } | InstKind::Invoke { .. } | InstKind::CallBr { .. }
    )
}

fn is_pointer(module: &Module, ty: TypeId) -> bool {
    matches!(module.types.get(ty), Type::Pointer(_))
}

/// `FPMathOperator::isSupportedFloatingPointType`.
fn is_supported_floating_point(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Float(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Float(_)),
        Type::Array { elem, .. } => is_supported_floating_point(module, *elem),
        Type::Struct { fields, .. } if !fields.is_empty() => {
            let first = fields[0];
            is_supported_floating_point(module, first) && fields.iter().all(|field| *field == first)
        }
        _ => false,
    }
}

fn fpmath(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(ty) = result_ty else {
        return;
    };
    if !is_supported_floating_point(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "fpmath requires a floating point result!",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.len() != 1 {
        fail_inst(errors, func_id, inst_id, "fpmath takes one operand!");
        return;
    }
    let Some((ty, value)) = metadata_constant(module, &operands[0]) else {
        fail_inst(errors, func_id, inst_id, "invalid fpmath accuracy!");
        return;
    };
    let ConstKind::Float(bits) = module.constant(value).kind else {
        fail_inst(errors, func_id, inst_id, "invalid fpmath accuracy!");
        return;
    };
    if !matches!(module.types.get(ty), Type::Float(FloatKind::Float)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "fpmath accuracy must have float type",
        );
        return;
    }
    let accuracy = f32::from_bits(bits as u32);
    if !(accuracy.is_finite() && accuracy != 0.0 && !accuracy.is_sign_negative()) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "fpmath accuracy not a positive number!",
        );
    }
}

fn nonnull(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(ty) = result_ty else {
        return;
    };
    if !is_pointer(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nonnull applies only to pointer types",
        );
        return;
    }
    if !(is_load(instruction) || is_phi(instruction)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nonnull applies only to load instructions or phi nodes, use attributes for \
             calls or invokes",
        );
        return;
    }
    if node_operands(module, node).is_none_or(|operands| !operands.is_empty()) {
        fail_inst(errors, func_id, inst_id, "nonnull metadata must be empty");
    }
}

fn noundef(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    if !(is_load(instruction) || is_phi(instruction)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "noundef applies only to load instructions or phi nodes",
        );
        return;
    }
    if node_operands(module, node).is_none_or(|operands| !operands.is_empty()) {
        fail_inst(errors, func_id, inst_id, "noundef metadata must be empty");
    }
}

fn align(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(ty) = result_ty else {
        return;
    };
    if !is_pointer(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "align applies only to pointer types",
        );
        return;
    }
    if !(is_load(instruction) || is_phi(instruction)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "align applies only to load instructions or phi nodes, use attributes for calls \
             or invokes",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.len() != 1 {
        fail_inst(errors, func_id, inst_id, "align takes one operand!");
        return;
    }
    let Some((bits, value)) = integer_constant(module, &operands[0]) else {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "align metadata value must be an i64!",
        );
        return;
    };
    if bits != 64 {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "align metadata value must be an i64!",
        );
        return;
    }
    if value == 0 || !value.is_power_of_two() {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "align metadata value must be a power of 2!",
        );
        return;
    }
    if value > MAXIMUM_ALIGNMENT {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "alignment is larger that implementation defined limit",
        );
    }
}

fn dereferenceable(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(ty) = result_ty else {
        return;
    };
    if !is_pointer(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "dereferenceable, dereferenceable_or_null apply only to pointer types",
        );
        return;
    }
    if !(is_load(instruction) || is_inttoptr(instruction) || is_phi(instruction)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "dereferenceable, dereferenceable_or_null apply only to load and inttoptr \
             instructions, use attributes for calls or invokes",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.len() != 1 {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "dereferenceable, dereferenceable_or_null take one operand!",
        );
        return;
    }
    if integer_constant(module, &operands[0]).is_none_or(|(bits, _)| bits != 64) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "dereferenceable, dereferenceable_or_null metadata value must be an i64!",
        );
    }
}

fn nofreeobj(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(ty) = result_ty else {
        return;
    };
    if !is_pointer(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nofreeobj applies only to pointer types",
        );
        return;
    }
    if !is_inttoptr(instruction) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nofreeobj applies only to inttoptr instruction",
        );
        return;
    }
    if node_operands(module, node).is_none_or(|operands| !operands.is_empty()) {
        fail_inst(errors, func_id, inst_id, "nofreeobj metadata must be empty");
    }
}

fn nofpclass(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    if !(is_load(instruction) || is_phi(instruction)) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nofpclass is only for loads and phi nodes",
        );
        return;
    }
    let Some(ty) = result_ty else {
        return;
    };
    if !is_supported_floating_point(module, ty) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "nofpclass only applies to floating-point typed loads",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.len() != 1 {
        fail_metadata(errors, node, "nofpclass must have exactly one entry");
        return;
    }
    let Some((bits, value)) = integer_constant(module, &operands[0]) else {
        fail_metadata(errors, node, "nofpclass entry must be a constant i32");
        return;
    };
    if bits != 32 {
        fail_metadata(errors, node, "nofpclass entry must be a constant i32");
        return;
    }
    if value == 0 {
        fail_metadata(
            errors,
            node,
            "'nofpclass' must have at least one test bit set",
        );
        return;
    }
    if value & !FP_CLASS_ALL != 0 {
        fail_metadata(errors, node, "Invalid value for 'nofpclass' test mask");
    }
}

fn access_group(module: &Module, node: MetadataId, errors: &mut Vec<VerifyError>) {
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.is_empty() {
        if !is_distinct(module, node) {
            fail_metadata(errors, node, "Access scope must be 'distinct'");
        }
        return;
    }
    for operand in operands {
        let Some(scope) = is_node(module, operand) else {
            fail_metadata(errors, node, "Access scope list must consist of MDNodes");
            return;
        };
        let valid = node_operands(module, scope)
            .is_some_and(|inner| inner.is_empty() && is_distinct(module, scope));
        if !valid {
            fail_metadata(
                errors,
                node,
                "Access scope list contains invalid access scope",
            );
            return;
        }
    }
}

fn call_stack(module: &Module, node: MetadataId, errors: &mut Vec<VerifyError>) {
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.is_empty() {
        fail_metadata(
            errors,
            node,
            "call stack metadata should have at least 1 operand",
        );
    }
    for operand in operands {
        if integer_constant(module, operand).is_none() {
            fail_metadata(
                errors,
                node,
                "call stack metadata operand should be constant integer",
            );
        }
    }
}

fn memprof(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let is_call = is_call_base(instruction);
    if !is_call {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!memprof metadata should only exist on calls",
        );
    } else if !module
        .functions
        .get(func_id)
        .inst_metadata
        .get(inst_id)
        .metadata
        .iter()
        .any(|attachment| attachment.kind == "callsite")
    {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!memprof metadata requires !callsite metadata",
        );
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.is_empty() {
        fail_metadata(
            errors,
            node,
            "!memprof annotations should have at least 1 metadata operand (MemInfoBlock)",
        );
    }
    for operand in operands {
        let Some(info) = is_node(module, operand) else {
            continue;
        };
        let Some(block) = node_operands(module, info) else {
            continue;
        };
        if block.len() < 2 {
            fail_metadata(
                errors,
                info,
                "Each !memprof MemInfoBlock should have at least 2 operands",
            );
        }
        let Some(first) = block.first() else {
            continue;
        };
        if matches!(first, MetadataOperand::Null) {
            fail_metadata(
                errors,
                info,
                "!memprof MemInfoBlock first operand should not be null",
            );
        } else if let Some(stack) = is_node(module, first) {
            call_stack(module, stack, errors);
        } else {
            fail_metadata(
                errors,
                info,
                "!memprof MemInfoBlock first operand should be an MDNode",
            );
        }
        if block
            .get(1)
            .is_some_and(|operand| metadata_string(module, operand).is_none())
        {
            fail_metadata(
                errors,
                info,
                "!memprof MemInfoBlock second operand should be an MDString",
            );
        }
        for operand in block.iter().skip(2) {
            let Some(pair) = is_node(module, operand) else {
                fail_metadata(
                    errors,
                    info,
                    "Not all !memprof MemInfoBlock operands 2 to N are MDNode",
                );
                continue;
            };
            let Some(pair) = node_operands(module, pair) else {
                continue;
            };
            if pair.len() != 2 {
                fail_metadata(
                    errors,
                    info,
                    "Not all !memprof MemInfoBlock operands 2 to N are MDNode with 2 operands",
                );
            } else if pair
                .iter()
                .any(|operand| integer_constant(module, operand).is_none())
            {
                fail_metadata(
                    errors,
                    info,
                    "Not all !memprof MemInfoBlock operands 2 to N are MDNode with ConstantInt operands",
                );
            }
        }
    }
}

fn callsite(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    if !is_call_base(instruction) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!callsite metadata should only exist on calls",
        );
    }
    call_stack(module, node, errors);
}

fn tbaa(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.is_empty() {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "TBAA metadata cannot have 0 operands",
        );
        return;
    }
    if !matches!(
        instruction.kind,
        InstKind::Load { .. }
            | InstKind::Store { .. }
            | InstKind::Call { .. }
            | InstKind::Invoke { .. }
            | InstKind::CallBr { .. }
            | InstKind::VaArg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::CmpXchg { .. }
    ) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "This instruction shall not have a TBAA access tag!",
        );
    }
    let base = is_node(module, &operands[0]);
    if base.is_none() || operands.len() < 3 {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "Old-style TBAA is no longer allowed, use struct-path TBAA instead",
        );
        return;
    }
    let access = operands.get(1).and_then(|operand| is_node(module, operand));
    let new_format = access.is_some_and(|access| new_format_tbaa(module, access));
    let expected = if new_format {
        "Access tag metadata must have either 4 or 5 operands"
    } else {
        "Struct tag metadata must have either 3 or 4 operands"
    };
    let count_ok = if new_format {
        matches!(operands.len(), 4 | 5)
    } else {
        operands.len() < 5
    };
    if !count_ok {
        fail_inst(errors, func_id, inst_id, expected);
    }
    if new_format
        && operands
            .get(3)
            .is_some_and(|operand| integer_constant(module, operand).is_none())
    {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "Access size field must be a constant",
        );
    }
    let immutable = if new_format { 4 } else { 3 };
    if operands.len() == immutable + 1 {
        match integer_constant(module, &operands[immutable]) {
            None => fail_inst(
                errors,
                func_id,
                inst_id,
                "Immutability tag on struct tag metadata must be a constant",
            ),
            Some((_, value)) if value > 1 => fail_inst(
                errors,
                func_id,
                inst_id,
                "Immutability part of the struct tag metadata must be either 0 or 1",
            ),
            Some(_) => {}
        }
    }
    let (Some(_), Some(access)) = (base, access) else {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "Malformed struct tag metadata: base and access-type should be non-null and point to Metadata nodes",
        );
        return;
    };
    if new_format {
        if !acyclic_tbaa_parents(module, access) {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "Cycle detected in access type parent chain",
            );
        }
    } else if !valid_scalar_tbaa(module, access, &mut FastHashSet::default()) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "Access type node must be a valid scalar type",
        );
    }
    if integer_constant(module, &operands[2]).is_none() {
        fail_inst(errors, func_id, inst_id, "Offset must be constant integer");
    }
}

fn new_format_tbaa(module: &Module, node: MetadataId) -> bool {
    node_operands(module, node)
        .is_some_and(|operands| operands.len() >= 3 && is_node(module, &operands[0]).is_some())
}

fn acyclic_tbaa_parents(module: &Module, node: MetadataId) -> bool {
    let mut visited = FastHashSet::default();
    let mut current = Some(node);
    while let Some(node) = current {
        if !visited.insert(node) {
            return false;
        }
        let Some(operands) = node_operands(module, node) else {
            return true;
        };
        current = if new_format_tbaa(module, node) {
            is_node(module, &operands[0])
        } else if operands.len() < 2 {
            None
        } else {
            is_node(module, &operands[1])
        };
    }
    true
}

fn valid_scalar_tbaa(
    module: &Module,
    node: MetadataId,
    visited: &mut FastHashSet<MetadataId>,
) -> bool {
    let Some(operands) = node_operands(module, node) else {
        return false;
    };
    if !matches!(operands.len(), 2 | 3) || metadata_string(module, &operands[0]).is_none() {
        return false;
    }
    if operands.len() == 3
        && integer_constant(module, &operands[2]).is_none_or(|(_, value)| value != 0)
    {
        return false;
    }
    let Some(parent) = is_node(module, &operands[1]) else {
        return false;
    };
    if !visited.insert(parent) {
        return false;
    }
    node_operands(module, parent).is_some_and(|operands| operands.len() < 2)
        || valid_scalar_tbaa(module, parent, visited)
}

fn tbaa_struct(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    node: MetadataId,
    checked: &mut MetadataCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if checked.tbaa_struct_ok(node) {
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    let before = errors.len();
    if operands.len() % 3 != 0 {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!tbaa.struct operands must come in groups of three",
        );
    }
    let mut previous: Option<u128> = None;
    for at in (0..operands.len() - operands.len() % 3).step_by(3) {
        let triple = &operands[at..at + 3];
        let offset = integer_constant(module, &triple[0]);
        if offset.is_none() {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!tbaa.struct field offset must be a constant integer",
            );
        }
        if integer_constant(module, &triple[1]).is_none() {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!tbaa.struct field size must be a constant integer",
            );
        }
        if !matches!(triple[2], MetadataOperand::Null) && is_node(module, &triple[2]).is_none() {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!tbaa.struct field tag must be null or an MDNode",
            );
        }
        if let Some((_, offset)) = offset {
            if previous.is_some_and(|previous| previous > offset) {
                fail_inst(
                    errors,
                    func_id,
                    inst_id,
                    "!tbaa.struct field offsets must be non-decreasing",
                );
            }
            previous = Some(offset);
        }
    }
    if errors.len() == before {
        checked.record_tbaa_struct_ok(node);
    }
}

fn mem_cache_hint(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let memory = matches!(
        instruction.kind,
        InstKind::Load { .. }
            | InstKind::Store { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::CmpXchg { .. }
            | InstKind::Call { .. }
            | InstKind::Invoke { .. }
            | InstKind::CallBr { .. }
    );
    if !memory {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!mem.cache_hint is only valid on memory operations",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    if operands.len() % 2 != 0 {
        fail_metadata(
            errors,
            node,
            "!mem.cache_hint must have even number of operands (operand_no, hint_node pairs)",
        );
    }
    let call_args = match &instruction.kind {
        InstKind::Call { data, .. }
        | InstKind::Invoke { data, .. }
        | InstKind::CallBr { data, .. } => Some(data.as_ref()),
        _ => None,
    };
    if let Some(data) = call_args {
        let intrinsic = match data.callee.kind() {
            OperandKind::Function(id) => module
                .functions
                .try_get(id)
                .and_then(|function| Intrinsic::lookup(module.name(function.name))),
            _ => None,
        };
        if intrinsic.is_none() {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!mem.cache_hint is not supported on non-intrinsic calls",
            );
        }
    }
    let mut operands_of_instruction: Vec<crate::value::Operand> = Vec::new();
    match call_args {
        Some(data) => operands_of_instruction.extend(data.args.iter().copied()),
        None => crate::module::for_each_operand(&instruction.kind, |operand| {
            operands_of_instruction.push(*operand);
        }),
    }
    let mut seen = FastHashSet::default();
    let mut last: Option<u64> = None;
    let mut index = 0;
    while index + 1 < operands.len() {
        let Some((bits, value)) = integer_constant(module, &operands[index]) else {
            fail_metadata(
                errors,
                node,
                "!mem.cache_hint must alternate between i32 operand numbers and metadata hint nodes",
            );
            index += 2;
            continue;
        };
        if bits != 32 || value >= 1u128 << 31 {
            fail_metadata(
                errors,
                node,
                "!mem.cache_hint operand number must be non-negative",
            );
            index += 2;
            continue;
        }
        let operand_no = value as u64;
        if operand_no >= operands_of_instruction.len() as u64 {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!mem.cache_hint operand number is out of range",
            );
            index += 2;
            continue;
        }
        if !is_pointer_or_pointer_vector(module, operands_of_instruction[operand_no as usize].ty) {
            fail_inst(
                errors,
                func_id,
                inst_id,
                "!mem.cache_hint operand number must refer to a pointer operand",
            );
        }
        if !seen.insert(operand_no) {
            fail_metadata(
                errors,
                node,
                "!mem.cache_hint contains duplicate operand number",
            );
        } else if last.is_some_and(|last| operand_no <= last) {
            fail_metadata(
                errors,
                node,
                "!mem.cache_hint operand numbers must be in increasing order",
            );
        }
        last = Some(operand_no);
        let Some(hint) = is_node(module, &operands[index + 1]) else {
            fail_metadata(
                errors,
                node,
                "!mem.cache_hint must alternate between i32 operand numbers and metadata hint nodes",
            );
            index += 2;
            continue;
        };
        let Some(pairs) = node_operands(module, hint) else {
            index += 2;
            continue;
        };
        if pairs.len() % 2 != 0 {
            fail_metadata(
                errors,
                hint,
                "!mem.cache_hint hint node must have even number of operands (key-value pairs)",
            );
        }
        let mut keys = FastHashSet::default();
        let mut pair = 0;
        while pair + 1 < pairs.len() {
            let Some(key) = metadata_string(module, &pairs[pair]) else {
                fail_metadata(errors, hint, "!mem.cache_hint key must be a string");
                pair += 2;
                continue;
            };
            if !keys.insert(key) {
                fail_metadata(
                    errors,
                    hint,
                    "!mem.cache_hint hint node contains duplicate key",
                );
            }
            let value = &pairs[pair + 1];
            if metadata_string(module, value).is_none() && integer_constant(module, value).is_none()
            {
                fail_metadata(
                    errors,
                    hint,
                    "!mem.cache_hint value must be a string or integer",
                );
            }
            pair += 2;
        }
        index += 2;
    }
}

fn is_pointer_or_pointer_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Pointer(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Pointer(_)),
        _ => false,
    }
}

fn callee_type(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    if !is_call_base(instruction) {
        fail_inst(
            errors,
            func_id,
            inst_id,
            "!callee_type metadata should only exist on calls",
        );
        return;
    }
    let Some(operands) = node_operands(module, node) else {
        return;
    };
    for operand in operands {
        let Some(callgraph) = is_node(module, operand) else {
            fail_metadata(
                errors,
                operand.child().unwrap_or(node),
                "The callee_type metadata must be a list of callgraph metadata nodes",
            );
            return;
        };
        let Some(inner) = node_operands(module, callgraph) else {
            fail_metadata(
                errors,
                callgraph,
                "The callee_type metadata must be a list of callgraph metadata nodes",
            );
            return;
        };
        if inner.len() != 1 {
            fail_metadata(
                errors,
                callgraph,
                "Well-formed callgraph metadata must contain exactly one operand",
            );
            return;
        }
        if metadata_string(module, &inner[0]).is_none() {
            fail_metadata(
                errors,
                callgraph,
                "The operand of callgraph metadata for functions must be an MDString",
            );
            return;
        }
    }
}

fn amdgpu_operand(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    node: MetadataId,
    message: &'static str,
    errors: &mut Vec<VerifyError>,
) -> Option<u128> {
    let operands = node_operands(module, node)?;
    if operands.len() != 1 {
        let mut error = Error::verify(format!("{message} must have exactly one operand"));
        push_dumps(
            &mut error,
            &[Dump::Inst(func_id, inst_id, None), Dump::Metadata(node)],
        );
        errors.push(error);
        return None;
    }
    match integer_constant(module, &operands[0]) {
        Some((32, value)) => Some(value),
        _ => {
            let mut error = Error::verify(format!("{message} operand must be an i32 constant"));
            push_dumps(
                &mut error,
                &[Dump::Inst(func_id, inst_id, None), Dump::Metadata(node)],
            );
            errors.push(error);
            None
        }
    }
}

fn amdgpu_cfs(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    let Some(value) = amdgpu_operand(module, func_id, inst_id, node, "!amdgpu.cfs", errors) else {
        return;
    };
    if value > 3 {
        let mut error = Error::verify("!amdgpu.cfs operand must be in the range [0, 3]");
        push_dumps(
            &mut error,
            &[Dump::Inst(func_id, inst_id, None), Dump::Metadata(node)],
        );
        errors.push(error);
    }
}

fn amdgpu_expected_active_lanes(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    node: MetadataId,
    errors: &mut Vec<VerifyError>,
) {
    amdgpu_operand(
        module,
        func_id,
        inst_id,
        node,
        "!amdgpu.expected.active.lanes",
        errors,
    );
}

fn annotation(module: &Module, node: MetadataId, errors: &mut Vec<VerifyError>) {
    let Some(operands) = node_operands(module, node) else {
        fail(errors, "annotation must be a tuple");
        return;
    };
    if operands.is_empty() {
        fail(errors, "annotation must have at least one operand");
        return;
    }
    for operand in operands {
        if metadata_string(module, operand).is_some() {
            continue;
        }
        let tuple_of_strings = is_node(module, operand).is_some_and(|child| {
            node_operands(module, child).is_some_and(|inner| {
                inner
                    .iter()
                    .all(|entry| metadata_string(module, entry).is_some())
            })
        });
        if !tuple_of_strings {
            fail(errors, "operands must be a string or a tuple of strings");
            return;
        }
    }
}
