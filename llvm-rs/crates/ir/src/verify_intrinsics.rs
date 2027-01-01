//! What the verifier checks about a call of one particular intrinsic:
//! the ported cases of `Verifier::visitIntrinsicCall` and
//! `AMDGPUVerifier::visitIntrinsicCall`.

use llvm_rust_support::Error;

use crate::constant::ConstKind;
use crate::function::{BlockId, FuncId};
use crate::inst::{CallData, CastOp, FcmpPred, InstId, InstKind, Instruction};
use crate::intrinsic_types::Intrinsic;
use crate::module::{Metadata, Module};
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};
use crate::verify::{Dump, VerifyError, push_dumps, with_arg_dump, without_dump};
use crate::verify_attrs::AttrCheckCache;

/// How the names of the intrinsics below start.
const CHECKED: &[&str] = &[
    "llvm.is.fpclass",
    "llvm.vp.is.fpclass",
    "llvm.stepvector",
    "llvm.sponentry",
    "llvm.mask.beforefirst",
    "llvm.vector.shuffle",
    "llvm.vector.repeat",
    "llvm.experimental.memset.pattern",
    "llvm.experimental.gc.relocate.",
    "llvm.aarch64.range.prefetch",
    "llvm.structured.alloca",
    "llvm.structured.gep",
    "llvm.nvvm.cp.async.bulk.global.to.shared.cta",
    "llvm.amdgcn.init.exec.from.input",
    "llvm.amdgcn.load.to.lds",
    "llvm.amdgcn.load.async.to.lds",
    "llvm.amdgcn.global.load.lds",
    "llvm.amdgcn.global.load.async.lds",
    "llvm.amdgcn.raw.buffer.load.lds",
    "llvm.amdgcn.raw.buffer.load.async.lds",
    "llvm.amdgcn.raw.ptr.buffer.load.lds",
    "llvm.amdgcn.raw.ptr.buffer.load.async.lds",
    "llvm.amdgcn.struct.buffer.load.lds",
    "llvm.amdgcn.struct.buffer.load.async.lds",
    "llvm.amdgcn.struct.ptr.buffer.load.lds",
    "llvm.amdgcn.struct.ptr.buffer.load.async.lds",
    "llvm.amdgcn.s.prefetch.data",
    "llvm.amdgcn.global.prefetch",
    "llvm.amdgcn.flat.prefetch",
    "llvm.amdgcn.av.load.",
    "llvm.amdgcn.av.store.",
    "llvm.gcroot",
    "llvm.gcwrite",
    "llvm.gcread",
    "llvm.get.active.lane.mask",
    "llvm.experimental.get.vector.length",
    "llvm.loop.dependence.war.mask",
    "llvm.loop.dependence.raw.mask",
    "llvm.ptrmask",
    "llvm.bswap",
    "llvm.reloc.none",
    "llvm.vector.partial.reduce.",
    "llvm.get.dynamic.area.offset",
    "llvm.threadlocal.address",
    "llvm.scmp.",
    "llvm.ucmp.",
    "llvm.amdgcn.mfma.scale.",
    "llvm.amdgcn.wmma.",
    CONSTRAINED,
    "llvm.fptrunc.round",
];

fn elementtype_text(attr: &str) -> Option<&str> {
    attr.strip_prefix("elementtype(")?.strip_suffix(')')
}

fn resolve_elementtype(
    module: &Module,
    checked: &mut AttrCheckCache,
    text: &str,
) -> Option<TypeId> {
    if let Some(name) = text.strip_prefix('%') {
        return module.types.lookup_named(name);
    }
    if let Some(ty) = checked.elementtype_type(text) {
        return ty;
    }
    let mut found = None;
    let mut spelling = String::new();
    for (id, _) in module.types.iter() {
        spelling.clear();
        crate::ty::write_type(&mut spelling, &module.types, id);
        if spelling == text {
            found = Some(id);
            break;
        }
    }
    checked.record_elementtype_type(text, found);
    found
}

fn indexed_type(module: &Module, ty: TypeId, index: Operand) -> Option<TypeId> {
    let integer = module.types.get(index.ty).int_bits().is_some();
    match module.types.get(ty) {
        Type::Struct { fields, .. } => {
            if !is_i32_or_i32_vector(module, index.ty) {
                return None;
            }
            let constant = match index.kind() {
                OperandKind::Const(id) => match module.constant(id).kind {
                    ConstKind::Int(value) => value,
                    _ => return None,
                },
                _ => return None,
            };
            fields.get(usize::try_from(constant).ok()?).copied()
        }
        Type::Array { elem, .. } | Type::Vector { elem, .. } if integer => Some(*elem),
        _ => None,
    }
}

fn is_i32_or_i32_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Int(bits) => *bits == 32,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Int(32)),
        _ => false,
    }
}

/// The operations with a rounding mode and an exception behaviour.
const CONSTRAINED: &str = "llvm.experimental.constrained.";

/// Checks a call whose arguments already match its function type.
pub(crate) fn verify_intrinsic_call(
    module: &Module,
    caller: FuncId,
    inst_id: InstId,
    data: &CallData,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let OperandKind::Function(id) = data.callee.kind() else {
        return;
    };
    let Some(function) = module.functions.try_get(id) else {
        return;
    };
    let name = module.name(function.name);
    // Most calls are of none of these: look the others up only, and the
    // prefixes only for names that can start with one.
    if !name.starts_with("llvm.") || !CHECKED.iter().any(|prefix| name.starts_with(prefix)) {
        return;
    }
    if name.starts_with("llvm.amdgcn.init.exec.from.input") {
        let inreg = data.args.first().is_some_and(|arg| match arg.kind() {
            OperandKind::Local(id) => {
                let function = module.functions.get(caller);
                let local = function.local(id);
                local.is_param()
                    && function
                        .param_attrs(id as usize)
                        .iter()
                        .any(|attr| attr.0.split_whitespace().any(|word| word == "inreg"))
            }
            _ => false,
        });
        if !inreg {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(call.call_error(
                "only inreg arguments to the parent function are valid as inputs to this intrinsic",
            ));
        }
        return;
    }
    if name.starts_with("llvm.amdgcn.") && name.contains("load") && name.contains(".lds") {
        let size = data.args.get(2).and_then(|arg| integer(module, *arg));
        if !matches!(size, Some(1 | 2 | 4 | 12 | 16)) {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(call.call_error(
                "invalid data size for load-to-LDS intrinsic; must be 1, 2, 4, 12, or 16",
            ));
        }
        return;
    }
    if name.starts_with("llvm.amdgcn.s.prefetch.data") {
        let addrspace = data
            .args
            .first()
            .and_then(|arg| match module.types.get(arg.ty) {
                Type::Pointer(addrspace) => Some(*addrspace),
                _ => None,
            });
        if !addrspace.is_some_and(|addrspace| {
            addrspace == 0 || addrspace == 1 || addrspace == 4 || addrspace > 9
        }) {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(
                call.call_error(
                    "llvm.amdgcn.s.prefetch.data only supports global or constant memory",
                ),
            );
        }
        return;
    }
    if name.starts_with("llvm.amdgcn.global.prefetch")
        || name.starts_with("llvm.amdgcn.flat.prefetch")
    {
        if let Some(value) = data.args.get(1).and_then(|arg| integer(module, *arg))
            && value > 63
        {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors
                .push(call.call_error(format!("immarg value {value} for arg 1 out of range set")));
        }
        return;
    }
    if name.starts_with("llvm.amdgcn.av.load.") || name.starts_with("llvm.amdgcn.av.store.") {
        let is_string = data.args.last().is_some_and(|arg| match arg.kind() {
            OperandKind::Metadata(id) => match module.metadata(id) {
                Metadata::Node { operands, .. } => {
                    operands.len() == 1
                        && operands.first().is_some_and(|operand| {
                            operand.child().is_some_and(|child| {
                                matches!(module.metadata(child), Metadata::String(_))
                            })
                        })
                }
                _ => false,
            },
            _ => false,
        });
        if !is_string {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(call.call_error(
                "the last argument to av load/store intrinsics must be a metadata string",
            ));
        }
        return;
    }
    if name.starts_with("llvm.nvvm.cp.async.bulk.global.to.shared.cta") {
        let ignore_oob = data
            .args
            .get(8)
            .and_then(|arg| integer(module, *arg))
            .is_some_and(|value| value != 0);
        let flag = data.args.last().and_then(|arg| integer(module, *arg));
        if ignore_oob && flag.is_some_and(|value| value != 0) {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(
                call.call_error(
                    "flag_valid_pattern must be 0 (disabled) when ignore_oob is enabled",
                ),
            );
        }
        return;
    }
    if name.starts_with("llvm.structured.alloca") {
        let has_element_type = data
            .ret_attrs
            .iter()
            .any(|attr| attr.0.starts_with("elementtype"));
        if !has_element_type {
            let call = Call {
                module,
                caller,
                inst_id,
                data,
            };
            errors.push(
                call.call_error("@llvm.structured.alloca calls require elementtype attribute."),
            );
        }
        return;
    }
    if name.starts_with("llvm.structured.gep") {
        let call = Call {
            module,
            caller,
            inst_id,
            data,
        };
        let Some(element_type) = data
            .arg_attrs
            .first()
            .and_then(|attrs| attrs.iter().find_map(|attr| elementtype_text(&attr.0)))
            .and_then(|text| resolve_elementtype(module, checked, text))
        else {
            errors.push(
                call.call_error("Intrinsic first parameter is missing an ElementType attribute"),
            );
            return;
        };
        let mut ty = element_type;
        for value in data.args.iter().skip(1) {
            let Some(next) = indexed_type(module, ty, *value) else {
                let mut error = call.call_error("Invalid index for structured gep");
                push_dumps(
                    &mut error,
                    &[match value.kind() {
                        OperandKind::Local(local) => Dump::Param(caller, local),
                        OperandKind::Const(constant) => Dump::Constant(constant),
                        OperandKind::Global(global) => Dump::Global(global),
                        OperandKind::Function(id) => Dump::Function(id),
                        OperandKind::Metadata(id) => Dump::Metadata(id),
                    }],
                );
                errors.push(error);
                return;
            };
            ty = next;
        }
        return;
    }
    if name.starts_with("llvm.aarch64.range.prefetch") {
        let call = Call {
            module,
            caller,
            inst_id,
            data,
        };
        for (index, message) in [
            (
                1,
                "write argument to llvm.aarch64.range.prefetch must be 0 or 1",
            ),
            (
                2,
                "stream argument to llvm.aarch64.range.prefetch must be 0 or 1",
            ),
        ] {
            if data.args.get(index).and_then(|arg| integer(module, *arg)) >= Some(2) {
                errors.push(call.call_error(message));
            }
        }
        return;
    }
    if name.starts_with("llvm.experimental.gc.relocate.") {
        check_gc_relocate(
            &Call {
                module,
                caller,
                inst_id,
                data,
            },
            errors,
        );
        return;
    }
    // C++ replaces this one by llvm.is.fpclass, which has an immediate mask.
    if name.starts_with("llvm.vp.is.fpclass.") {
        if let Some(mask) = data.args.get(1) {
            match integer(module, *mask) {
                Some(mask) => errors.extend(fpclass_mask_error(mask)),
                None => errors.push(with_arg_dump(
                    Error::verify("immarg operand has non-immediate parameter"),
                    1,
                )),
            }
        }
        return;
    }
    let Some(intrinsic) = Intrinsic::lookup(name) else {
        return;
    };
    // The declaration has the error if this is no signature.
    if intrinsic
        .match_signature(&module.types, data.fn_ty)
        .is_err()
    {
        return;
    }
    let call = Call {
        module,
        caller,
        inst_id,
        data,
    };
    let error = match intrinsic.base_name() {
        "llvm.is.fpclass" => call.fpclass(),
        "llvm.gcroot" => call.gcroot(),
        "llvm.gcwrite" | "llvm.gcread" => call.gc_access(),
        "llvm.get.active.lane.mask" => {
            call.lane_mask("get_active_lane_mask: element type is not i1")
        }
        "llvm.loop.dependence.war.mask" | "llvm.loop.dependence.raw.mask" => {
            call.lane_mask("loop_dependence_mask: element type is not i1")
        }
        "llvm.experimental.get.vector.length" => call.get_vector_length(),
        "llvm.ptrmask" => call.ptrmask(),
        "llvm.bswap" => call.bswap(),
        "llvm.reloc.none" => call.reloc_none(),
        "llvm.vector.partial.reduce.add" | "llvm.vector.partial.reduce.fadd" => {
            call.partial_reduce()
        }
        "llvm.get.dynamic.area.offset" => call.dynamic_area_offset(),
        "llvm.threadlocal.address" => call.threadlocal_address(),
        "llvm.stepvector" => call.stepvector(),
        "llvm.sponentry" => call.sponentry(),
        "llvm.mask.beforefirst" => call.mask_beforefirst(),
        "llvm.vector.shuffle" => call.vector_shuffle(),
        "llvm.vector.repeat" => call.vector_repeat(),
        "llvm.experimental.memset.pattern" => call.memset_pattern(),
        "llvm.scmp" | "llvm.ucmp" => call.three_way_compare(),
        "llvm.amdgcn.mfma.scale.f32.16x16x128.f8f6f4"
        | "llvm.amdgcn.mfma.scale.f32.32x32x64.f8f6f4" => call.scaled_matrices(&MFMA_SCALE),
        "llvm.amdgcn.wmma.f32.16x16x128.f8f6f4"
        | "llvm.amdgcn.wmma.scale.f32.16x16x128.f8f6f4"
        | "llvm.amdgcn.wmma.scale16.f32.16x16x128.f8f6f4" => call.scaled_matrices(&WMMA_SCALE),
        "llvm.fptrunc.round" => call.fptrunc_round(),
        name => name
            .strip_prefix(CONSTRAINED)
            .and_then(|operation| call.constrained(operation)),
    };
    errors.extend(error);
}

/// `convertStrToRoundingMode`.
fn is_rounding_mode(text: &str) -> bool {
    matches!(
        text,
        "round.dynamic"
            | "round.tonearest"
            | "round.tonearestaway"
            | "round.downward"
            | "round.upward"
            | "round.towardzero"
    )
}

/// The integer that an operand is, if it is a constant one.
fn integer(module: &Module, operand: Operand) -> Option<u128> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    match module.constant(id).kind {
        ConstKind::Int(value) => Some(value),
        _ => None,
    }
}

/// The test mask has only the ten FPClassTest bits. C++ reports it with no
/// value after it.
/// `Triple::isAMDGPU`: the arch is `amdgpu` or the legacy `amdgcn`.
pub(crate) fn target_is_amdgpu(module: &Module) -> bool {
    module.target_triple.as_deref().is_some_and(|triple| {
        triple
            .split('-')
            .next()
            .is_some_and(|arch| arch == "amdgcn" || arch.starts_with("amdgpu"))
    })
}

/// `verifyAMDGPUAlloca`: the address spaces an alloca may use.
pub(crate) fn verify_amdgpu_alloca(
    module: &Module,
    caller: FuncId,
    inst_id: InstId,
    instruction: &Instruction,
    block: Option<BlockId>,
    errors: &mut Vec<VerifyError>,
) {
    if !target_is_amdgpu(module) {
        return;
    }
    let InstKind::Alloca {
        addrspace, count, ..
    } = instruction.kind
    else {
        return;
    };
    if addrspace != 5 && addrspace != 13 {
        let mut error = Error::verify("alloca on amdgpu must be in addrspace(5) or addrspace(13)");
        push_dumps(&mut error, &[Dump::Inst(caller, inst_id, None)]);
        errors.push(error);
        return;
    }
    if addrspace == 13 {
        let entry = module.functions.get(caller).entry();
        let static_alloca =
            entry == block && count.is_none_or(|count| integer(module, count).is_some());
        if !static_alloca {
            let mut error = Error::verify("dynamic alloca on amdgpu must be in addrspace(5)");
            push_dumps(&mut error, &[Dump::Inst(caller, inst_id, None)]);
            errors.push(error);
        }
    }
}

fn is_pointer_or_pointer_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Pointer(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Pointer(_)),
        _ => false,
    }
}

/// `Verifier::visitIntrinsicCall` for `llvm.experimental.gc.relocate`.
fn check_gc_relocate(call: &Call<'_>, errors: &mut Vec<VerifyError>) {
    if !is_pointer_or_pointer_vector(call.module, call.data.ret_ty) {
        errors.push(call.call_error("gc.relocate must return a pointer or a vector of pointers"));
        return;
    }
    let function = call.module.functions.get(call.caller);
    let token = call.data.args.first().copied();
    let statepoint = match token.map(Operand::kind) {
        Some(OperandKind::Local(id)) => {
            let def = function.local(id).def();
            match def.map(|def| &function.insts[def].kind) {
                Some(InstKind::Call { data, .. })
                | Some(InstKind::Invoke { data, .. })
                | Some(InstKind::CallBr { data, .. }) => match data.callee.kind() {
                    OperandKind::Function(id)
                        if call
                            .module
                            .name(call.module.functions.get(id).name)
                            .starts_with("llvm.experimental.gc.statepoint") =>
                    {
                        Some(data.as_ref())
                    }
                    _ => None,
                },
                // An invoke statepoint reaches its landingpad on an edge; the
                // token and bounds are checked through that predecessor.
                Some(InstKind::LandingPad { .. }) => return,
                _ => None,
            }
        }
        Some(OperandKind::Const(id)) => match call.module.constants.get(id).kind {
            ConstKind::Undef => return,
            _ => return,
        },
        _ => None,
    };
    let Some(statepoint) = statepoint else {
        errors.push(call.call_error("gc relocate is incorrectly tied to the statepoint"));
        return;
    };
    let Some(base) = call
        .data
        .args
        .get(1)
        .and_then(|arg| integer(call.module, *arg))
    else {
        errors.push(call.call_error("gc.relocate operand #2 must be integer offset"));
        return;
    };
    let Some(derived) = call
        .data
        .args
        .get(2)
        .and_then(|arg| integer(call.module, *arg))
    else {
        errors.push(call.call_error("gc.relocate operand #3 must be integer offset"));
        return;
    };
    let bundle = statepoint
        .operand_bundles
        .iter()
        .find(|bundle| bundle.tag == "gc-live");
    if let Some(bundle) = bundle {
        if base >= bundle.inputs.len() as u128 {
            errors.push(call.call_error("gc.relocate: statepoint base index out of bounds"));
            return;
        }
        if derived >= bundle.inputs.len() as u128 {
            errors.push(call.call_error("gc.relocate: statepoint derived index out of bounds"));
            return;
        }
    }
    let input = |index: u128| {
        let index = usize::try_from(index).ok()?;
        bundle
            .and_then(|bundle| bundle.inputs.get(index).copied())
            .or_else(|| statepoint.args.get(index).copied())
    };
    let Some(base_value) = input(base) else {
        return;
    };
    let Some(derived_value) = input(derived) else {
        return;
    };
    if !is_pointer_or_pointer_vector(call.module, base_value.ty)
        || !is_pointer_or_pointer_vector(call.module, derived_value.ty)
    {
        errors.push(call.call_error("gc.relocate: relocated value must be a pointer"));
        return;
    }
    if call.data.ret_ty != derived_value.ty {
        errors.push(call.call_error("gc.relocate: must return the type of the relocated value"));
    }
}

fn fpclass_mask_error(mask: u128) -> Option<VerifyError> {
    (mask & !0x3ff != 0).then(|| {
        without_dump(Error::verify(
            "unsupported bits for llvm.is.fpclass test mask",
        ))
    })
}

/// The operands of an AMDGPU matrix instruction whose elements are small
/// floating-point numbers packed in i32 vectors.
struct PackedMatrices {
    /// The two matrices, by argument number.
    sources: [usize; 2],
    /// The number of each one's element format.
    formats: [usize; 2],
    format_errors: [&'static str; 2],
    /// The sizes a matrix may have, and the size that the 8-bit, the 6-bit and
    /// the 4-bit formats need.
    sizes: [u32; 3],
}

const MFMA_SCALE: PackedMatrices = PackedMatrices {
    sources: [0, 1],
    formats: [3, 4],
    format_errors: [
        "invalid value for cbsz format",
        "invalid value for blgp format",
    ],
    sizes: [8, 6, 4],
};

const WMMA_SCALE: PackedMatrices = PackedMatrices {
    sources: [1, 3],
    formats: [0, 2],
    format_errors: ["invalid value for matrix format"; 2],
    sizes: [16, 12, 8],
};

struct Call<'a> {
    module: &'a Module,
    caller: FuncId,
    inst_id: InstId,
    data: &'a CallData,
}

impl Call<'_> {
    fn arg_type(&self, index: usize) -> Option<&Type> {
        Some(self.module.types.get(self.data.args.get(index)?.ty))
    }

    /// The error that C++ reports with the call itself as the value.
    fn call_error(&self, message: impl Into<String>) -> VerifyError {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Inst(self.caller, self.inst_id, None)]);
        error
    }

    fn caller_has_gc(&self) -> bool {
        self.module
            .functions
            .try_get(self.caller)
            .and_then(|function| function.gc())
            .is_some_and(|gc| !gc.is_empty())
    }

    /// The alloca that an argument reaches through `stripPointerCasts`.
    fn alloca_argument(&self, index: usize) -> Option<InstId> {
        let function = self.module.functions.try_get(self.caller)?;
        let mut operand = *self.data.args.get(index)?;
        let mut steps = 0;
        loop {
            match operand.kind() {
                OperandKind::Local(id) => {
                    steps += 1;
                    if steps > function.insts.len() {
                        return None;
                    }
                    let inst_id = function.local(id).def()?;
                    match &function.insts[inst_id].kind {
                        InstKind::Cast {
                            op: CastOp::BitCast | CastOp::AddrSpaceCast,
                            value,
                            ..
                        } => operand = *value,
                        InstKind::Gep { ptr, indices, .. }
                            if indices
                                .iter()
                                .all(|index| integer(self.module, index.value) == Some(0)) =>
                        {
                            operand = *ptr;
                        }
                        InstKind::Alloca { .. } => return Some(inst_id),
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
    }

    /// `Intrinsic::gcroot`.
    fn gcroot(&self) -> Option<VerifyError> {
        let alloca = match self.alloca_argument(0) {
            Some(alloca) => alloca,
            None => {
                return Some(self.call_error("llvm.gcroot parameter #1 must be an alloca."));
            }
        };
        let root = *self.data.args.get(1)?;
        if !matches!(
            root.kind(),
            OperandKind::Const(_) | OperandKind::Global(_) | OperandKind::Function(_)
        ) {
            return Some(self.call_error("llvm.gcroot parameter #2 must be a constant."));
        }
        let function = self.module.functions.try_get(self.caller)?;
        let InstKind::Alloca { elem_ty, .. } = &function.insts[alloca].kind else {
            return None;
        };
        if !matches!(self.module.types.get(*elem_ty), Type::Pointer(_))
            && matches!(
                root.kind(),
                OperandKind::Const(id) if self.module.constant(id).kind == ConstKind::Null
            )
        {
            return Some(self.call_error(
                "llvm.gcroot parameter #1 must either be a pointer alloca, or argument #2 \
                 must be a non-null constant.",
            ));
        }
        (!self.caller_has_gc()).then(|| self.call_error("Enclosing function does not use GC."))
    }

    /// `Intrinsic::gcwrite` and `Intrinsic::gcread` only require a GC function.
    fn gc_access(&self) -> Option<VerifyError> {
        (!self.caller_has_gc()).then(|| self.call_error("Enclosing function does not use GC."))
    }

    /// The value of an integer constant argument, sign extended.
    fn signed_integer(&self, index: usize) -> Option<i128> {
        let operand = *self.data.args.get(index)?;
        let OperandKind::Const(id) = operand.kind() else {
            return None;
        };
        let constant = self.module.constant(id);
        let bits = self.module.types.get(constant.ty).int_bits()?;
        let ConstKind::Int(value) = constant.kind else {
            return None;
        };
        if bits == 0 || bits > 128 {
            return None;
        }
        let shift = 128 - bits;
        Some(((value << shift) as i128) >> shift)
    }

    /// `Intrinsic::get_active_lane_mask` and the two loop dependence masks.
    fn lane_mask(&self, message: &'static str) -> Option<VerifyError> {
        let result = self.result();
        let scalar = match result {
            Type::Vector { elem, .. } => self.module.types.get(*elem),
            other => other,
        };
        (!matches!(scalar, Type::Int(1))).then(|| self.call_error(message))
    }

    fn get_vector_length(&self) -> Option<VerifyError> {
        (self.signed_integer(1)? <= 0)
            .then(|| self.call_error("get_vector_length: VF must be positive"))
    }

    /// The index size in bits of a pointer or a vector of pointers.
    fn pointer_index_bits(&self, ty: &Type) -> Option<u64> {
        let addrspace = match ty {
            Type::Pointer(addrspace) => *addrspace,
            Type::Vector { elem, .. } => match self.module.types.get(*elem) {
                Type::Pointer(addrspace) => *addrspace,
                _ => return None,
            },
            _ => return None,
        };
        Some(self.module.layout_specs().index_size_in_bits(addrspace))
    }

    fn ptrmask(&self) -> Option<VerifyError> {
        let ty0 = self.arg_type(0)?;
        let ty1 = self.arg_type(1)?;
        let is_pointer = match ty0 {
            Type::Pointer(_) => true,
            Type::Vector { elem, .. } => matches!(self.module.types.get(*elem), Type::Pointer(_)),
            _ => false,
        };
        if !is_pointer {
            return Some(self.call_error(
                "llvm.ptrmask intrinsic first argument must be pointer or vector of pointers",
            ));
        }
        let index_bits = self.pointer_index_bits(ty0)?;
        let mask_bits = self.scalar_bits(ty1)?;
        (index_bits != u64::from(mask_bits)).then(|| {
            self.call_error(
                "llvm.ptrmask intrinsic second argument bitwidth must match pointer index type \
                 size of first argument",
            )
        })
    }

    fn bswap(&self) -> Option<VerifyError> {
        (self.scalar_bits(self.result())? % 16 != 0)
            .then(|| self.call_error("bswap must be an even number of bytes"))
    }

    fn reloc_none(&self) -> Option<VerifyError> {
        let operand = self.data.args.first()?;
        let is_string = matches!(
            operand.kind(),
            OperandKind::Metadata(id) if matches!(self.module.metadata(id), Metadata::String(_))
        );
        (!is_string).then(|| self.call_error("llvm.reloc.none argument must be a metadata string"))
    }

    fn partial_reduce(&self) -> Option<VerifyError> {
        let (
            Type::Vector {
                elem: acc_elem,
                len: acc_width,
                ..
            },
            Type::Vector {
                elem: vec_elem,
                len: vec_width,
                ..
            },
        ) = (self.arg_type(0)?, self.arg_type(1)?)
        else {
            return None;
        };
        if *acc_width == 0 || vec_width % acc_width != 0 {
            return Some(without_dump(Error::verify(
                "Invalid vector widths for partial reduction. The width of the input vector must \
                 be a positive integer multiple of the width of the accumulator vector.",
            )));
        }
        (acc_elem != vec_elem).then(|| {
            self.call_error(
                "The element type of the input vector must match the element type of the \
                 accumulator vector.",
            )
        })
    }

    fn threadlocal_address(&self) -> Option<VerifyError> {
        let operand = *self.data.args.first()?;
        match operand.kind() {
            OperandKind::Global(id) => {
                (!self.module.globals[id].tls_model.is_thread_local()).then(|| {
                    self.call_error("llvm.threadlocal.address operand isThreadLocal() must be true")
                })
            }
            OperandKind::Function(_) => Some(
                self.call_error("llvm.threadlocal.address operand isThreadLocal() must be true"),
            ),
            _ => Some(
                self.call_error("llvm.threadlocal.address first argument must be a GlobalValue"),
            ),
        }
    }

    fn dynamic_area_offset(&self) -> Option<VerifyError> {
        let Type::Int(bits) = self.result() else {
            return None;
        };
        let pointer_bits = self
            .module
            .layout_specs()
            .pointer_size_in_bits(self.module.layout_specs().alloca_addrspace);
        (pointer_bits != u64::from(*bits)).then(|| {
            self.call_error(
                "get_dynamic_area_offset result type must match alloca address space width",
            )
        })
    }

    fn result(&self) -> &Type {
        self.module.types.get(self.data.ret_ty)
    }

    fn scalar_bits(&self, ty: &Type) -> Option<u32> {
        match ty {
            Type::Vector { elem, .. } => self.module.types.get(*elem).int_bits(),
            other => other.int_bits(),
        }
    }

    fn fpclass(&self) -> Option<VerifyError> {
        fpclass_mask_error(integer(self.module, *self.data.args.get(1)?)?)
    }

    fn stepvector(&self) -> Option<VerifyError> {
        (self.scalar_bits(self.result())? < 8).then(|| {
            Error::verify(
                "stepvector only supported for vectors of integers with a bitwidth of at least 8.",
            )
        })
    }

    /// The text of a metadata argument that is a string.
    fn string(&self, index: usize) -> Option<&str> {
        let OperandKind::Metadata(id) = self.data.args.get(index)?.kind() else {
            return None;
        };
        match self.module.metadata(id) {
            Metadata::String(text) => std::str::from_utf8(text.as_ref()).ok(),
            _ => None,
        }
    }

    fn fptrunc_round(&self) -> Option<VerifyError> {
        let OperandKind::Metadata(mode) = self.data.args.get(1)?.kind() else {
            return None;
        };
        if !matches!(self.module.metadata(mode), Metadata::String(_)) {
            let mut error = Error::verify(
                "invalid value for llvm.fptrunc.round metadata operand \
                 (the operand should be a string)",
            );
            push_dumps(&mut error, &[Dump::Metadata(mode)]);
            return Some(error);
        }
        let mode = self.string(1).unwrap_or_default();
        (!is_rounding_mode(mode) || mode == "round.dynamic")
            .then(|| Error::verify("unsupported rounding mode argument"))
    }

    /// `Verifier::visitConstrainedFPIntrinsic`.
    fn constrained(&self, operation: &str) -> Option<VerifyError> {
        let is_compare = matches!(operation, "fcmp" | "fcmps");
        if is_compare
            && !self.string(2).is_some_and(|predicate| {
                !matches!(
                    FcmpPred::parse(predicate),
                    None | Some(FcmpPred::True | FcmpPred::False)
                )
            })
        {
            return Some(Error::verify(
                "invalid predicate for constrained FP comparison intrinsic",
            ));
        }
        let width = |ty: TypeId| match self.module.types.get(ty) {
            Type::Vector { elem, .. } => self.module.type_store_size(*elem),
            _ => self.module.type_store_size(ty),
        };
        let from = width(self.data.args.first()?.ty);
        let to = width(self.data.ret_ty);
        if operation == "fptrunc" && from <= to {
            return Some(Error::verify(
                "Intrinsic first argument's type must be larger than result type",
            ));
        }
        if operation == "fpext" && from >= to {
            return Some(Error::verify(
                "Intrinsic first argument's type must be smaller than result type",
            ));
        }
        let exceptions = self.data.args.len().checked_sub(1)?;
        if !matches!(
            self.string(exceptions),
            Some("fpexcept.ignore" | "fpexcept.maytrap" | "fpexcept.strict")
        ) {
            return Some(Error::verify("invalid exception behavior argument"));
        }
        // An operation that rounds has two metadata arguments.
        let mode = exceptions.checked_sub(1)?;
        let rounds = !is_compare && matches!(self.arg_type(mode)?, Type::Metadata);
        (rounds && !self.string(mode).is_some_and(is_rounding_mode))
            .then(|| Error::verify("invalid rounding mode argument"))
    }

    fn sponentry(&self) -> Option<VerifyError> {
        let stack = self.module.alloca_address_space();
        (!matches!(self.result(), Type::Pointer(addrspace) if *addrspace == stack))
            .then(|| Error::verify("llvm.sponentry must return a pointer to the stack"))
    }

    fn mask_beforefirst(&self) -> Option<VerifyError> {
        (self.scalar_bits(self.result()) != Some(1))
            .then(|| Error::verify("mask.beforefirst element type must be i1"))
    }

    fn three_way_compare(&self) -> Option<VerifyError> {
        (self.scalar_bits(self.result())? < 2)
            .then(|| Error::verify("result type must be at least 2 bits wide"))
    }

    fn vector_shuffle(&self) -> Option<VerifyError> {
        let count = |ty: &Type| match ty {
            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
            _ => None,
        };
        (count(self.arg_type(1)?) != count(self.result())).then(|| {
            Error::verify(
                "vector_shuffle mask must have the same number of elements as the result.",
            )
        })
    }

    fn vector_repeat(&self) -> Option<VerifyError> {
        let Type::Vector {
            elem,
            len,
            scalable: false,
        } = self.arg_type(0)?
        else {
            return Some(Error::verify(
                "vector_repeat argument must be a fixed-length vector.",
            ));
        };
        let Type::Vector {
            elem: result_elem,
            len: result_len,
            scalable: true,
        } = self.result()
        else {
            return Some(Error::verify(
                "vector_repeat result must be a scalable vector.",
            ));
        };
        if elem != result_elem {
            return Some(Error::verify(
                "vector_repeat argument and result must have the same element type.",
            ));
        }
        (len != result_len).then(|| {
            Error::verify(
                "vector_repeat argument and result must have the same minimum element count.",
            )
        })
    }

    fn memset_pattern(&self) -> Option<VerifyError> {
        let pattern: TypeId = self.data.args.get(1)?.ty;
        if !self.module.is_sized_type(pattern) {
            return Some(Error::verify(
                "unsized types cannot be used as memset patterns",
            ));
        }
        let size = self.module.type_store_size(pattern);
        if size == 0 {
            return Some(Error::verify(
                "zero-sized types cannot be used as memset patterns",
            ));
        }
        (size != self.module.type_alloc_size(pattern)).then(|| {
            Error::verify("memset pattern type must have equal store and allocation sizes")
        })
    }

    fn scaled_matrices(&self, matrices: &PackedMatrices) -> Option<VerifyError> {
        let mut needed = [0; 2];
        for (at, &index) in matrices.formats.iter().enumerate() {
            needed[at] = match integer(self.module, *self.data.args.get(index)?)? {
                0 | 1 => matrices.sizes[0],
                2 | 3 => matrices.sizes[1],
                4 => matrices.sizes[2],
                _ => return Some(Error::verify(matrices.format_errors[at])),
            };
        }
        let mut lengths = [0; 2];
        for (at, &index) in matrices.sources.iter().enumerate() {
            lengths[at] = match self.arg_type(index)? {
                Type::Vector {
                    elem,
                    len,
                    scalable: false,
                } if matches!(self.module.types.get(*elem), Type::Int(32))
                    && matrices.sizes.contains(len) =>
                {
                    *len
                }
                _ => {
                    let [large, middle, small] = matrices.sizes;
                    return Some(Error::verify(format!(
                        "operand {index} must be {small}, {middle} or {large} element i32 vector"
                    )));
                }
            };
        }
        lengths
            .iter()
            .zip(needed)
            .any(|(&length, needed)| length < needed)
            .then(|| Error::verify("invalid vector type for format"))
    }
}
