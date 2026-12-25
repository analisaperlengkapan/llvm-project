//! `Verifier::visitGlobalVariable`: the variables LLVM gives a meaning
//! (`llvm.global_ctors`, `llvm.global_dtors`, `llvm.used` and
//! `llvm.compiler.used`), and the types and sizes a variable may have.

use llvm_rust_support::{Error, FastHashMap, FastHashSet};

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::inst::CastOp;
use crate::linkage::Linkage;
use crate::module::{
    Global, GlobalId, GlobalKind, Module, for_each_const_expr_operand, for_each_operand,
};
use crate::ty::{Type, TypeId};
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, push_dumps, without_dump};
use crate::verify_attrs::TypeMeasures;

/// Checks every global variable. Like C++'s `Check`, the first failure ends
/// the checks of a variable.
pub(crate) fn verify_global_variables(module: &Module, errors: &mut Vec<VerifyError>) {
    let special: FastHashSet<GlobalId> = module
        .globals
        .iter()
        .filter(|(_, global)| {
            global.kind == GlobalKind::Variable && is_special_name(module.name(global.name))
        })
        .map(|(id, _)| id)
        .collect();
    let used = if special.is_empty() {
        FastHashSet::default()
    } else {
        used_globals(module, &special)
    };
    let mut types = TypeMeasures::default();
    let mut address_bits = FastHashMap::default();
    for (id, global) in module.globals.iter() {
        if global.kind != GlobalKind::Variable || !module.types.is_valid(global.ty) {
            continue;
        }
        let result = if special.contains(&id) {
            let name = module.name(global.name);
            verify_special(module, id, global, name, used.contains(&id))
        } else {
            Ok(())
        };
        let result = result.and_then(|()| {
            // Any address space holds a scalar.
            if matches!(
                module.types.get(global.ty),
                Type::Int(..=128) | Type::Float(_) | Type::Pointer(_)
            ) {
                return Ok(());
            }
            let bits = *address_bits
                .entry(global.addrspace)
                .or_insert_with(|| module.address_bits(global.addrspace));
            verify_type(module, id, global, bits, &mut types)
        });
        if let Err(error) = result {
            errors.push(error);
        }
    }
}

fn on_global(id: GlobalId, message: &str) -> VerifyError {
    let mut error = Error::verify(message);
    push_dumps(&mut error, &[Dump::Global(id)]);
    error
}

/// Whether `visitGlobalVariable` knows the name.
fn is_special_name(name: &str) -> bool {
    matches!(
        name,
        "llvm.global_ctors" | "llvm.global_dtors" | "llvm.used" | "llvm.compiler.used"
    )
}

fn verify_special(
    module: &Module,
    id: GlobalId,
    global: &Global,
    name: &str,
    used: bool,
) -> Result<(), VerifyError> {
    if global.init.is_some() && global.linkage != Linkage::Appending {
        return Err(on_global(
            id,
            "invalid linkage for intrinsic global variable",
        ));
    }
    if used {
        return Err(on_global(id, "invalid uses of intrinsic global variable"));
    }
    // The appending linkage of anything else than an array is an error of
    // its own.
    let Type::Array { elem, .. } = module.types.get(global.ty) else {
        return Ok(());
    };
    let wrong_type = || on_global(id, "wrong type for intrinsic global variable");
    if !name.ends_with("used") {
        return verify_structors(module, *elem, wrong_type);
    }
    if !matches!(module.types.get(*elem), Type::Pointer(_)) {
        return Err(wrong_type());
    }
    let Some(init) = global.init else {
        return Ok(());
    };
    let ConstKind::Aggregate(members) = &module.constant(init).kind else {
        let mut error = Error::verify("wrong initializer for intrinsic global variable");
        push_dumps(&mut error, &[Dump::Constant(init)]);
        return Err(error);
    };
    for &member in members {
        let value = strip_pointer_casts(module, OperandKind::Const(member));
        let (is_symbol, is_named, dump) = match value {
            OperandKind::Global(target) => (
                true,
                !module.is_unnamed_global(target),
                Dump::Global(target),
            ),
            OperandKind::Function(target) => (
                true,
                !module.is_unnamed_function(target),
                Dump::Function(target),
            ),
            OperandKind::Const(id) => (false, false, Dump::Constant(id)),
            _ => continue,
        };
        if is_symbol && is_named {
            continue;
        }
        let mut error = Error::verify(if is_symbol {
            format!("members of {name} must be named")
        } else {
            format!("invalid {name} member")
        });
        push_dumps(&mut error, &[dump]);
        return Err(error);
    }
    Ok(())
}

/// The element type of `llvm.global_ctors` and `llvm.global_dtors`:
/// `{ i32, ptr, ptr }`, with the function in the program address space.
fn verify_structors(
    module: &Module,
    elem: TypeId,
    wrong_type: impl Fn() -> VerifyError,
) -> Result<(), VerifyError> {
    let Type::Struct { fields, .. } = module.types.get(elem) else {
        return Err(wrong_type());
    };
    let program = module.program_address_space();
    let (priority, function) = match fields.as_slice() {
        [priority, function] | [priority, function, _] => (*priority, *function),
        _ => return Err(wrong_type()),
    };
    if !matches!(module.types.get(priority), Type::Int(32))
        || !matches!(module.types.get(function), Type::Pointer(space) if *space == program)
    {
        return Err(wrong_type());
    }
    let Some(data) = fields.get(2) else {
        return Err(without_dump(Error::verify(
            "the third field of the element type is mandatory, specify ptr null to migrate \
             from the obsoleted 2-field form",
        )));
    };
    if !matches!(module.types.get(*data), Type::Pointer(_)) {
        return Err(wrong_type());
    }
    // A signed function (`ptrauth`) is an error too, once llvm-rs has them.
    Ok(())
}

fn verify_type(
    module: &Module,
    id: GlobalId,
    global: &Global,
    address_bits: u64,
    types: &mut TypeMeasures,
) -> Result<(), VerifyError> {
    if module.is_scalable_type(global.ty) {
        return Err(on_global(id, "Globals cannot contain scalable types"));
    }
    if module.is_sized_type(global.ty) {
        let size = types.alloc_size(module, global.ty);
        if address_bits < 64 && size >> address_bits != 0 {
            return Err(on_global(
                id,
                "Global variable is too large to fit into the address space",
            ));
        }
    }
    Ok(())
}

/// `Value::stripPointerCasts` for a constant. A global or a function comes
/// back as such, however the module holds it.
fn strip_pointer_casts(module: &Module, mut value: OperandKind) -> OperandKind {
    while let OperandKind::Const(id) = value {
        value = match &module.constant(id).kind {
            ConstKind::Global(global) => OperandKind::Global(*global),
            ConstKind::Function(function) => OperandKind::Function(*function),
            ConstKind::Expr(ConstExpr::Cast {
                op: CastOp::BitCast | CastOp::AddrSpaceCast,
                value,
            }) => value.kind(),
            ConstKind::Expr(ConstExpr::Gep(gep))
                if gep.indices.iter().all(|index| {
                    matches!(index.value.kind(), OperandKind::Const(index)
                        if matches!(module.constant(index).kind, ConstKind::Int(0)))
                }) =>
            {
                gep.ptr.kind()
            }
            _ => break,
        };
    }
    value
}

/// Which of the `wanted` variables an initializer, a function or an
/// instruction uses.
fn used_globals(module: &Module, wanted: &FastHashSet<GlobalId>) -> FastHashSet<GlobalId> {
    let mut used = FastHashSet::default();
    let mut visited: FastHashSet<ConstId> = FastHashSet::default();
    let mut stack = Vec::new();
    let mut visit = |value: OperandKind| {
        stack.push(value);
        while let Some(value) = stack.pop() {
            let id = match value {
                OperandKind::Global(global) => {
                    if wanted.contains(&global) {
                        used.insert(global);
                    }
                    continue;
                }
                OperandKind::Const(id) if visited.insert(id) => id,
                _ => continue,
            };
            match &module.constant(id).kind {
                ConstKind::Global(global) => stack.push(OperandKind::Global(*global)),
                ConstKind::Aggregate(elements) => {
                    stack.extend(elements.iter().map(|&element| OperandKind::Const(element)));
                }
                ConstKind::Expr(expr) => {
                    for_each_const_expr_operand(expr, |operand| stack.push(operand.kind()));
                }
                _ => {}
            }
        }
    };
    for (_, global) in module.globals.iter() {
        if let Some(init) = global.init {
            visit(OperandKind::Const(init));
        }
    }
    for (_, function) in module.functions.iter() {
        let values = [
            function.personality(),
            function.prefix(),
            function.prologue(),
        ];
        for value in values.into_iter().flatten() {
            visit(value.kind());
        }
        for (_, inst) in function.insts.iter() {
            for_each_operand(&inst.kind, |operand| visit(operand.kind()));
        }
    }
    used
}
