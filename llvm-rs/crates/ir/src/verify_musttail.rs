//! `Verifier::verifyMustTailCall`.

use llvm_rust_support::Error;

use crate::constant::ConstKind;
use crate::function::FuncId;
use crate::inst::{CallData, InstId, InstKind};
use crate::intrinsic_types::Intrinsic;
use crate::module::Module;
use crate::ty::Type;
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, push_dumps, value_dump, without_dump};
use crate::verify_attrs::{AttrCheckCache, called_function, refused_by_tail_cc};

/// Checks a `musttail` call after all other checks of a call. `next` is the
/// instruction after it. Like C++'s `Check`, the first failure ends it.
pub(crate) fn verify_musttail_call(
    module: &Module,
    caller: FuncId,
    (inst_id, next): (InstId, Option<InstId>),
    data: &CallData,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let function = &module.functions[caller];
    let on_call = |message: &str| {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Inst(caller, inst_id, None)]);
        error
    };
    if matches!(data.callee.kind(), OperandKind::Const(id)
        if matches!(module.constant(id).kind, ConstKind::InlineAsm(_)))
    {
        errors.push(on_call("cannot use musttail call with inline asm"));
        return;
    }
    let (
        Type::Function {
            ret: caller_ret,
            params: caller_params,
            varargs: caller_varargs,
        },
        Type::Function {
            ret: callee_ret,
            params: callee_params,
            varargs: callee_varargs,
        },
    ) = (module.types.get(function.ty), module.types.get(data.fn_ty))
    else {
        return;
    };
    let mismatch = if caller_varargs != callee_varargs {
        "cannot guarantee tail call due to mismatched varargs"
    } else if caller_ret != callee_ret {
        "cannot guarantee tail call due to mismatched return types"
    } else if function.calling_conv != data.calling_conv {
        "cannot guarantee tail call due to mismatched calling conv"
    } else {
        ""
    };
    if !mismatch.is_empty() {
        errors.push(on_call(mismatch));
        return;
    }
    let Some((next, InstKind::Ret { value })) = next.map(|next| (next, &function.insts[next].kind))
    else {
        errors.push(on_call("musttail call must precede a ret"));
        return;
    };
    let returns_call = value.is_none_or(|value| match value.kind() {
        OperandKind::Local(local) => function.inst_result(inst_id) == Some(local),
        OperandKind::Const(id) => matches!(
            module.constant(id).kind,
            ConstKind::Undef | ConstKind::Poison
        ),
        _ => false,
    });
    if !returns_call {
        let mut error = Error::verify("musttail call result must be returned");
        push_dumps(&mut error, &[Dump::Inst(caller, next, None)]);
        errors.push(error);
        return;
    }
    let caller_abi = checked.caller_abi(module, caller, function);
    // These two have their own rules: only some ABI attributes are allowed,
    // the callee may have other parameters, and varargs are refused.
    let convention = match data.calling_conv {
        18 => Some("tailcc"),
        20 => Some("swifttailcc"),
        _ => None,
    };
    if let Some(convention) = convention {
        let refused = |name: &str, role: &str| {
            without_dump(Error::verify(format!(
                "{name} attribute not allowed in {convention} musttail {role}"
            )))
        };
        let in_caller = caller_abi.refused.iter();
        errors.extend(in_caller.map(|name| refused(name, "caller")));
        for attrs in data.arg_attrs.iter().take(callee_params.len()) {
            let attrs = checked.abi_attributes(module, attrs);
            errors.extend(refused_by_tail_cc(&attrs).map(|name| refused(name, "callee")));
        }
        if *caller_varargs {
            errors.push(without_dump(Error::verify(format!(
                "cannot guarantee {convention} tail call for varargs function"
            ))));
        }
        return;
    }
    let is_intrinsic = called_function(module, data)
        .is_some_and(|callee| Intrinsic::lookup(module.name(callee.name)).is_some());
    if !is_intrinsic && caller_params != callee_params {
        errors.push(on_call(if caller_params.len() != callee_params.len() {
            "cannot guarantee tail call due to mismatched parameter counts"
        } else {
            "cannot guarantee tail call due to mismatched parameter types"
        }));
        return;
    }
    // An intrinsic may have fewer arguments than the caller has parameters.
    // C++ then reads past them (divergence D-0061).
    let different = caller_abi
        .params
        .iter()
        .zip(&data.args)
        .enumerate()
        .find(|(index, (params, _))| {
            let attrs = data.arg_attrs.get(*index);
            let attrs = attrs.map(|attrs| checked.abi_attributes(module, attrs));
            attrs.unwrap_or_default() != **params
        })
        .map(|(index, _)| index)
        .or(caller_abi.last.filter(|last| *last >= data.args.len()));
    let Some(index) = different else {
        return;
    };
    let mut error =
        on_call("cannot guarantee tail call due to mismatched ABI impacting function attributes");
    // C++ prints operand `index`: the inputs of the bundles and then the callee
    // follow the arguments.
    let bundles = data
        .operand_bundles
        .iter()
        .flat_map(|bundle| &bundle.inputs);
    let mut operands = data.args.iter().chain(bundles).chain([&data.callee]);
    if let Some(operand) = operands.nth(index) {
        push_dumps(&mut error, &value_dump(caller, function, *operand));
    }
    errors.push(error);
}
