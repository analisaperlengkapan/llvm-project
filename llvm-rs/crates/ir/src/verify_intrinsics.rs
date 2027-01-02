//! What the verifier checks about a call of one particular intrinsic:
//! the ported cases of `Verifier::visitIntrinsicCall`. Those for garbage
//! collection are in `verify_gc.rs`, and the AMDGPU ones in
//! `verify_amdgpu.rs`.

use llvm_rust_support::Error;

use crate::constant::ConstKind;
use crate::function::{FuncId, Function};
use crate::inst::{CallData, FcmpPred, InstId};
use crate::intrinsic_types::Intrinsic;
use crate::module::{Metadata, Module};
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};
use crate::verify::{
    Dump, VerifyError, gep_struct_index, push_dumps, value_dump, with_arg_dump, without_dump,
};
use crate::verify_amdgpu::PREFIX as AMDGPU;
use crate::verify_attrs::{AttrCheckCache, ELEMENTTYPE, called_function};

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
    "llvm.experimental.gc.",
    "llvm.aarch64.range.prefetch",
    "llvm.structured.alloca",
    "llvm.structured.gep",
    "llvm.nvvm.cp.async.bulk.global.to.shared.cta",
    AMDGPU,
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
    CONSTRAINED,
    "llvm.fptrunc.round",
];

/// `StructuredGEPInst::getTypeAtIndex`.
fn indexed_type(module: &Module, ty: TypeId, index: Operand) -> Option<TypeId> {
    let (scalar, scalable) = match module.types.get(index.ty) {
        Type::Vector { elem, scalable, .. } => (module.types.get(*elem), *scalable),
        other => (other, false),
    };
    let Type::Int(bits) = scalar else {
        return None;
    };
    match module.types.get(ty) {
        // `StructType::indexValid`.
        Type::Struct { fields, .. } if *bits == 32 && !scalable => {
            let field = gep_struct_index(module, &index)?;
            fields.get(usize::try_from(field).ok()?).copied()
        }
        Type::Array { elem, .. } | Type::Vector { elem, .. } => Some(*elem),
        _ => None,
    }
}

/// The operations with a rounding mode and an exception behaviour.
const CONSTRAINED: &str = "llvm.experimental.constrained.";

/// Checks a call whose arguments already match its function type. `next` is
/// the instruction after the call.
pub(crate) fn verify_intrinsic_call(
    module: &Module,
    caller: FuncId,
    (inst_id, next): (InstId, Option<InstId>),
    data: &CallData,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let Some(function) = called_function(module, data) else {
        return;
    };
    let name = module.name(function.name);
    // Most calls are of none of these: look the others up only, and the
    // prefixes only for names that can start with one.
    if !name.starts_with("llvm.") || !CHECKED.iter().any(|prefix| name.starts_with(prefix)) {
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
        next,
        data,
    };
    let error = match intrinsic.base_name() {
        "llvm.is.fpclass" => call.fpclass(),
        "llvm.experimental.gc.statepoint" => call.gc_statepoint(checked),
        "llvm.experimental.gc.result" => call.gc_result(checked),
        "llvm.experimental.gc.relocate" => call.gc_relocate(checked),
        "llvm.aarch64.range.prefetch" => call.range_prefetch(),
        "llvm.structured.alloca" => call.structured_alloca(checked),
        "llvm.structured.gep" => call.structured_gep(checked),
        "llvm.nvvm.cp.async.bulk.global.to.shared.cta"
        | "llvm.nvvm.cp.async.bulk.global.to.shared.cta.relaxed" => call.async_bulk_copy(),
        "llvm.gcroot" => call.gcroot(checked),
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
        "llvm.fptrunc.round" => call.fptrunc_round(),
        name if name.starts_with(AMDGPU) => {
            call.amdgpu(name, checked, errors);
            None
        }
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
pub(crate) fn integer(module: &Module, operand: Operand) -> Option<u128> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    match module.constant(id).kind {
        ConstKind::Int(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn is_pointer_or_pointer_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Pointer(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Pointer(_)),
        _ => false,
    }
}

/// The test mask has only the ten FPClassTest bits. C++ reports it with no
/// value after it.
fn fpclass_mask_error(mask: u128) -> Option<VerifyError> {
    (mask & !0x3ff != 0).then(|| {
        without_dump(Error::verify(
            "unsupported bits for llvm.is.fpclass test mask",
        ))
    })
}

/// A call of an intrinsic.
pub(crate) struct Call<'a> {
    pub module: &'a Module,
    /// The function with the call in it.
    pub caller: FuncId,
    pub inst_id: InstId,
    /// The instruction after the call in its block.
    pub next: Option<InstId>,
    pub data: &'a CallData,
}

impl<'a> Call<'a> {
    pub(crate) fn function(&self) -> &'a Function {
        &self.module.functions[self.caller]
    }

    pub(crate) fn arg_type(&self, index: usize) -> Option<&Type> {
        Some(self.module.types.get(self.data.args.get(index)?.ty))
    }

    /// The error that C++ reports with the call itself as the value.
    pub(crate) fn call_error(&self, message: impl Into<String>) -> VerifyError {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Inst(self.caller, self.inst_id, None)]);
        error
    }

    /// An argument as C++ prints it.
    pub(crate) fn argument_dump(&self, index: usize) -> Dump {
        let value = self.data.args.get(index);
        let value = value.and_then(|value| value_dump(self.caller, self.function(), *value).pop());
        value.unwrap_or(Dump::Argument(self.caller, self.inst_id, index as u32))
    }

    fn range_prefetch(&self) -> Option<VerifyError> {
        [
            (
                1,
                "write argument to llvm.aarch64.range.prefetch must be 0 or 1",
            ),
            (
                2,
                "stream argument to llvm.aarch64.range.prefetch must be 0 or 1",
            ),
        ]
        .into_iter()
        .find(|(index, _)| {
            let value = self.data.args.get(*index);
            value.and_then(|value| integer(self.module, *value)) >= Some(2)
        })
        .map(|(_, message)| self.call_error(message))
    }

    fn structured_alloca(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        let on_call = checked.facts(self.module, &self.data.ret_attrs);
        let on_callee = called_function(self.module, self.data)
            .map(|function| checked.facts(self.module, &function.ret_attrs));
        let has_type =
            on_call.has(ELEMENTTYPE) || on_callee.is_some_and(|facts| facts.has(ELEMENTTYPE));
        (!has_type).then(|| {
            self.call_error("@llvm.structured.alloca calls require elementtype attribute.")
        })
    }

    fn structured_gep(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        let on_argument = |message, index| {
            let mut error = self.call_error(message);
            push_dumps(&mut error, &[self.argument_dump(index)]);
            Some(error)
        };
        let Some(mut ty) = checked.argument_type(self.module, self.data, 0, ELEMENTTYPE) else {
            return on_argument(
                "Intrinsic first parameter is missing an ElementType attribute",
                0,
            );
        };
        for (at, index) in self.data.args.iter().enumerate().skip(1) {
            match indexed_type(self.module, ty, *index) {
                Some(next) => ty = next,
                None => return on_argument("Invalid index for structured gep", at),
            }
        }
        None
    }

    fn async_bulk_copy(&self) -> Option<VerifyError> {
        let args = &self.data.args;
        let ignores_out_of_bounds = integer(self.module, *args.get(8)?)? == 1;
        let valid_pattern = integer(self.module, *args.last()?)?;
        (ignores_out_of_bounds && valid_pattern != 0).then(|| {
            self.call_error("flag_valid_pattern must be 0 (disabled) when ignore_oob is enabled")
        })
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
        Some(self.module.address_bits(addrspace))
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
        let message = match self.data.args.first()?.kind() {
            OperandKind::Global(id) if self.module.globals[id].tls_model.is_thread_local() => {
                return None;
            }
            OperandKind::Global(_) | OperandKind::Function(_) => {
                "llvm.threadlocal.address operand isThreadLocal() must be true"
            }
            _ => "llvm.threadlocal.address first argument must be a GlobalValue",
        };
        Some(without_dump(Error::verify(message)))
    }

    fn dynamic_area_offset(&self) -> Option<VerifyError> {
        let Type::Int(bits) = self.result() else {
            return None;
        };
        let pointer_bits = self.module.pointer_bits(self.module.alloca_address_space());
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
}
