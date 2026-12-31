//! The per-kind metadata checks of `Verifier::visitInstruction`, ported from
//! `llvm/lib/IR/Verifier.cpp`. The messages are those of C++ llvm-as.

use llvm_rust_support::Error;

use crate::constant::ConstKind;
use crate::function::FuncId;
use crate::inst::InstId;
use crate::inst::{CastOp, InstKind, Instruction, MetadataAttachment};
use crate::module::{Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::{FloatKind, Type, TypeId};
use crate::verify::{Dump, VerifyError, metadata_constant, metadata_string, push_dumps};

/// `Value::MaximumAlignment`.
const MAXIMUM_ALIGNMENT: u128 = 1 << 29;

/// `fcAllFlags`.
const FP_CLASS_ALL: u128 = 0x3ff;

pub(crate) fn verify_instruction_metadata(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    result_ty: Option<TypeId>,
    attachments: &[MetadataAttachment],
    errors: &mut Vec<VerifyError>,
) {
    for attachment in attachments {
        let node = attachment.node;
        match attachment.kind.as_str() {
            "fpmath" => fpmath(module, func_id, inst_id, result_ty, node, errors),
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
