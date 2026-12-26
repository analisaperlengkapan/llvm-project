//! Auto-upgrade for legacy NVVM intrinsics.

use std::sync::Arc;

use llvm_rust_support::{Error, FastHashSet, Result, Symbol};

use crate::constant::ConstKind;
use crate::function::{BlockId, FuncId, Function, LocalId, empty_attributes};
use crate::inst::{
    AtomicOrdering, AtomicRmwOp, CallData, CastOp, CmpXchgData, FastMath, IcmpPred, InstKind,
    Instruction, MetadataAttachment, SyncScope, TailKind, alignment,
};
use crate::intrinsic_legacy::is_upgraded_signature;
use crate::intrinsic_types::Intrinsic;
use crate::module::{Metadata, Module};
use crate::ty::{FloatKind, Type, TypeId};
use crate::value::{Operand, OperandKind};

fn ensure_decl(
    module: &mut Module,
    name: &str,
    ret: TypeId,
    params: &[TypeId],
) -> (FuncId, TypeId) {
    let symbol = module.intern(name);
    let fn_ty = module.types.function(ret, params.to_vec(), false);
    let id = module.function_or_insert(symbol);
    let declaration = &mut module.functions[id];
    if declaration.ty != fn_ty || !declaration.is_declaration {
        let signature: Vec<(Option<Symbol>, TypeId)> =
            params.iter().map(|&ty| (None, ty)).collect();
        declaration.replace_signature(fn_ty, &signature);
        declaration.is_declaration = true;
        declaration.is_placeholder = false;
    }
    (id, fn_ty)
}

fn fresh_local(
    module: &mut Module,
    function: FuncId,
    ty: TypeId,
    inst: crate::inst::InstId,
) -> LocalId {
    module.fresh_local(function, ty, inst)
}

fn call_data(
    target: FuncId,
    target_ty: TypeId,
    ret: TypeId,
    args: Vec<Operand>,
    fastmath: FastMath,
) -> CallData {
    CallData {
        ret_ty: ret,
        fn_ty: target_ty,
        callee: Operand::function(target_ty, target),
        arg_attrs: vec![Arc::new(Vec::new()); args.len()],
        args,
        fastmath,
        calling_conv: 0,
        operand_bundles: Vec::new(),
        ret_attrs: empty_attributes(),
        attrs: empty_attributes(),
        attr_group: None,
    }
}

fn add_call(
    module: &mut Module,
    function: FuncId,
    block: BlockId,
    target: FuncId,
    target_ty: TypeId,
    ret: TypeId,
    args: Vec<Operand>,
    result: Option<LocalId>,
    fastmath: FastMath,
) -> crate::inst::InstId {
    let data = call_data(target, target_ty, ret, args, fastmath);
    let inst = module.functions[function].add_inst(
        block,
        Instruction::new(InstKind::Call {
            tail: TailKind::None,
            data: Box::new(data),
        }),
    );
    if !module.types.get(ret).is_void() {
        let local = result.unwrap_or_else(|| fresh_local(module, function, ret, inst));
        module.functions[function].set_inst_result(inst, Some(local));
        module.functions[function].define_local(local, ret, inst);
    }
    inst
}

fn add_cast(
    module: &mut Module,
    function: FuncId,
    block: BlockId,
    op: CastOp,
    value: Operand,
    to: TypeId,
    result: Option<LocalId>,
) -> crate::inst::InstId {
    let inst = module.functions[function].add_inst(
        block,
        Instruction::new(InstKind::Cast {
            op,
            value,
            to,
            flags: 0,
        }),
    );
    let local = result.unwrap_or_else(|| fresh_local(module, function, to, inst));
    module.functions[function].set_inst_result(inst, Some(local));
    module.functions[function].define_local(local, to, inst);
    inst
}

fn replace(
    function: &mut Function,
    block: BlockId,
    old: crate::inst::InstId,
    new: &[crate::inst::InstId],
) {
    let original_len = function.blocks[block].insts.len().saturating_sub(new.len());
    function.defer_inst_replacement(block, original_len, old, new);
    function.set_inst_result(old, None);
}

fn int_value(module: &Module, operand: Operand) -> Option<u128> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    match module.constant(id).kind {
        ConstKind::Int(value) => Some(value),
        _ => None,
    }
}

fn sync_scope(module: &mut Module, name: &str, callee: &str) -> Result<SyncScope> {
    if name.is_empty() {
        return Ok(SyncScope::System);
    }
    module
        .intern_sync_scope(name)
        .map(SyncScope::Custom)
        .ok_or_else(|| upgrade_error(callee, &format!("upgrades to {TOO_MANY_SCOPES}")))
}

/// What an upgrade reports for a 254th custom scope (divergence D-0007).
pub(crate) const TOO_MANY_SCOPES: &str = "a 254th custom synchronization scope, past LLVM's limit";

fn called_functions(module: &Module) -> FastHashSet<FuncId> {
    let mut called = FastHashSet::default();
    for (_, function) in module.functions.iter() {
        for (_, block) in function.blocks.iter() {
            for &inst in &block.insts {
                let data = match &function.insts[inst].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data,
                    _ => continue,
                };
                if let OperandKind::Function(id) = data.callee.kind() {
                    called.insert(id);
                }
            }
        }
    }
    called
}

/// Whether `function` is an NVVM intrinsic that AutoUpgrade.cpp replaces
/// (upgradeIntrinsicFunction1).
fn is_old(module: &Module, function: &Function) -> bool {
    let name = module.name(function.name);
    let param_count = function.param_count();
    let Some(rest) = name.strip_prefix("llvm.nvvm.") else {
        return false;
    };
    // These kept their names when their types changed.
    if rest.starts_with("cp.async.bulk.") || rest == "mapa.shared.cluster" {
        return module.types.is_valid(function.ty)
            && Intrinsic::lookup(name).is_some_and(|intrinsic| {
                is_upgraded_signature(&module.types, intrinsic, name, function.ty)
            });
    }
    // The intrinsics that match an LLVM intrinsic exactly are upgraded only
    // when the declaration has that intrinsic's arity; otherwise they are
    // left alone.
    match rest {
        "brev32" | "brev64" | "clz.i" | "popc.i" => return param_count == 1,
        "max.s" | "max.i" | "max.ll" | "max.us" | "max.ui" | "max.ull" | "min.s" | "min.i"
        | "min.ll" | "min.us" | "min.ui" | "min.ull" => return param_count == 2,
        _ => {}
    }
    matches!(
        rest,
        "clz.ll"
            | "popc.ll"
            | "h2f"
            | "abs.i"
            | "abs.ll"
            | "fabs.f"
            | "fabs.ftz.f"
            | "fabs.d"
            | "tanh.approx.f32"
            | "bitcast.f2i"
            | "bitcast.i2f"
            | "bitcast.d2ll"
            | "bitcast.ll2d"
            | "rotate.b32"
            | "rotate.right.b64"
            | "rotate.b64"
            | "swap.lo.hi.b64"
            | "barrier0"
            | "barrier.n"
            | "bar.sync"
            | "barrier"
            | "barrier.sync"
            | "barrier.sync.cnt"
            | "barrier0.popc"
            | "barrier0.and"
            | "barrier0.or"
            | "ex2.approx.f"
            | "ex2.approx.d"
            | "ex2.approx.f16x2"
            | "ex2.approx.ftz.f"
    ) || rest.starts_with("ptr.gen.to.")
        || (rest.starts_with("ptr.") && rest.contains(".to.gen"))
        || rest.starts_with("ldg.global.")
        || rest.starts_with("atomic.load.")
        || (rest.starts_with("atomic.") && rest.contains(".gen."))
}

#[allow(clippy::too_many_arguments)]
fn finish_call(
    module: &mut Module,
    function: FuncId,
    block: BlockId,
    old_inst: crate::inst::InstId,
    old_result: Option<LocalId>,
    old_callee: FuncId,
    new_name: &str,
    ret: TypeId,
    params: &[TypeId],
    args: Vec<Operand>,
    fastmath: FastMath,
    same_name: bool,
    retire: &mut FastHashSet<FuncId>,
    in_place: &mut FastHashSet<FuncId>,
) {
    if same_name {
        in_place.insert(old_callee);
    } else {
        retire.insert(old_callee);
    }
    let (target, target_ty) = ensure_decl(module, new_name, ret, params);
    let call = add_call(
        module, function, block, target, target_ty, ret, args, old_result, fastmath,
    );
    replace(&mut module.functions[function], block, old_inst, &[call]);
}

pub(crate) fn upgrade_nvvm_intrinsics(module: &mut Module) -> Result<()> {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        data: CallData,
        result: Option<LocalId>,
        callee: FuncId,
        name: String,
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
                if !is_old(module, &module.functions[callee]) {
                    continue;
                }
                let name = module.name(module.functions[callee].name).to_string();
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    data: (**data).clone(),
                    result: function.inst_result(inst_id),
                    callee,
                    name,
                });
            }
        }
    }

    let i1_ty = module.types.int(1);
    let _i8_ty = module.types.int(8);
    let _i16_ty = module.types.int(16);
    let i32_ty = module.types.int(32);
    let i64_ty = module.types.int(64);
    let void_ty = module.types.void();
    let half_ty = module.types.float(FloatKind::Half);
    let float_ty = module.types.float(FloatKind::Float);
    let _double_ty = module.types.float(FloatKind::Double);
    let mut retire = FastHashSet::default();
    let mut in_place = FastHashSet::default();
    // Each upgrade defines the call's result local again. C++ hands the new
    // value to replaceAllUsesWith, which fails an assertion when its type is
    // not the call's: divergence D-0005.
    let results: Vec<(FuncId, LocalId, TypeId, String)> = work
        .iter()
        .filter_map(|item| {
            let local = item.result?;
            Some((item.function, local, item.data.ret_ty, item.name.clone()))
        })
        .collect();

    for item in work {
        let Some(rest) = item.name.strip_prefix("llvm.nvvm.") else {
            continue;
        };
        let result = item.result;
        let args = item.data.args.clone();
        // The intrinsic's name fixes which arguments the upgrade reads, and
        // a declaration may have fewer. C++ fails an assertion there
        // (CallBase::getArgOperand); Rust rejects the module, so a partial
        // upgrade is never seen: divergence D-0002.
        macro_rules! arg {
            ($index:expr) => {
                match args.get($index) {
                    Some(arg) => *arg,
                    None => return Err(missing_argument(&item.name, $index)),
                }
            };
        }

        if rest == "brev32" || rest == "brev64" {
            let ty = item.data.ret_ty;
            let width = if rest == "brev32" { 32 } else { 64 };
            let name = format!("llvm.bitreverse.i{width}");
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                &name,
                ty,
                &[ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "clz.i" {
            let ty = item.data.ret_ty;
            let false_value = Operand::constant(i1_ty, module.const_int(i1_ty, 0));
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.ctlz.i32",
                ty,
                &[ty, i1_ty],
                vec![arg!(0), false_value],
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "clz.ll" {
            let Some(old_result) = result else {
                continue;
            };
            let false_value = Operand::constant(i1_ty, module.const_int(i1_ty, 0));
            let (target, target_ty) =
                ensure_decl(module, "llvm.ctlz.i64", i64_ty, &[i64_ty, i1_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                i64_ty,
                vec![arg!(0), false_value],
                None,
                FastMath::default(),
            );
            let call_local = module.functions[item.function]
                .inst_result(call)
                .expect("ctlz result");
            let trunc = add_cast(
                module,
                item.function,
                item.block,
                CastOp::Trunc,
                Operand::local(i64_ty, call_local),
                i32_ty,
                Some(old_result),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call, trunc],
            );
            continue;
        }

        if rest == "popc.i" {
            let ty = item.data.ret_ty;
            let width = match module.types.get(ty) {
                Type::Int(bits) | Type::Byte(bits) => *bits,
                _ => 32,
            };
            let name = format!("llvm.ctpop.i{width}");
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                &name,
                ty,
                &[ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "popc.ll" {
            let Some(old_result) = result else {
                continue;
            };
            let (target, target_ty) = ensure_decl(module, "llvm.ctpop.i64", i64_ty, &[i64_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                i64_ty,
                args,
                None,
                FastMath::default(),
            );
            let call_local = module.functions[item.function]
                .inst_result(call)
                .expect("ctpop result");
            let trunc = add_cast(
                module,
                item.function,
                item.block,
                CastOp::Trunc,
                Operand::local(i64_ty, call_local),
                i32_ty,
                Some(old_result),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call, trunc],
            );
            continue;
        }

        if rest == "h2f" {
            let Some(old_result) = result else {
                continue;
            };
            let cast = add_cast(
                module,
                item.function,
                item.block,
                CastOp::BitCast,
                arg!(0),
                half_ty,
                None,
            );
            let cast_local = module.functions[item.function]
                .inst_result(cast)
                .expect("half cast");
            let ext = add_cast(
                module,
                item.function,
                item.block,
                CastOp::FPExt,
                Operand::local(half_ty, cast_local),
                float_ty,
                Some(old_result),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[cast, ext],
            );
            continue;
        }

        if rest == "abs.i" || rest == "abs.ll" {
            let ty = item.data.ret_ty;
            let true_value = Operand::constant(i1_ty, module.const_int(i1_ty, 1));
            let width = if rest == "abs.i" { 32 } else { 64 };
            let name = format!("llvm.abs.i{width}");
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                &name,
                ty,
                &[ty, i1_ty],
                vec![arg!(0), true_value],
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "fabs.f" || rest == "fabs.ftz.f" || rest == "fabs.d" {
            let name = match rest {
                "fabs.f" => "llvm.nvvm.fabs.f32",
                "fabs.ftz.f" => "llvm.nvvm.fabs.ftz.f32",
                _ => "llvm.nvvm.fabs.f64",
            };
            let ty = item.data.ret_ty;
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                name,
                ty,
                &[ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "tanh.approx.f32" {
            let mut fastmath = FastMath::default();
            fastmath.set("afn");
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.tanh.f32",
                float_ty,
                &[float_ty],
                args,
                fastmath,
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        let maxmin = match rest {
            "max.s" | "max.i" | "max.ll" => Some(("smax", true)),
            "max.us" | "max.ui" | "max.ull" => Some(("umax", false)),
            "min.s" | "min.i" | "min.ll" => Some(("smin", true)),
            "min.us" | "min.ui" | "min.ull" => Some(("umin", false)),
            _ => None,
        };
        if let Some((op, _signed)) = maxmin {
            let ty = item.data.ret_ty;
            let width = match module.types.get(ty) {
                Type::Int(bits) | Type::Byte(bits) => *bits,
                _ => 32,
            };
            let name = format!("llvm.{op}.i{width}");
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                &name,
                ty,
                &[ty, ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if let Some(kind) = rest.strip_prefix("bitcast.")
            && matches!(kind, "f2i" | "i2f" | "ll2d" | "d2ll")
        {
            let cast = add_cast(
                module,
                item.function,
                item.block,
                CastOp::BitCast,
                arg!(0),
                item.data.ret_ty,
                result,
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[cast],
            );
            continue;
        }

        if rest == "rotate.b32" {
            let Some(old_result) = result else {
                continue;
            };
            let (target, target_ty) =
                ensure_decl(module, "llvm.fshl.i32", i32_ty, &[i32_ty, i32_ty, i32_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                i32_ty,
                vec![arg!(0), arg!(0), arg!(1)],
                Some(old_result),
                FastMath::default(),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if rest == "rotate.b64" || rest == "rotate.right.b64" {
            let Some(old_result) = result else {
                continue;
            };
            let shift = add_cast(
                module,
                item.function,
                item.block,
                CastOp::ZExt,
                arg!(1),
                i64_ty,
                None,
            );
            let shift_local = module.functions[item.function]
                .inst_result(shift)
                .expect("shift zext");
            let op = if rest == "rotate.b64" { "fshl" } else { "fshr" };
            let name = format!("llvm.{op}.i64");
            let (target, target_ty) = ensure_decl(module, &name, i64_ty, &[i64_ty, i64_ty, i64_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                i64_ty,
                vec![arg!(0), arg!(0), Operand::local(i64_ty, shift_local)],
                Some(old_result),
                FastMath::default(),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[shift, call],
            );
            continue;
        }

        if rest == "swap.lo.hi.b64" {
            let Some(old_result) = result else {
                continue;
            };
            let shift = module.const_int(i64_ty, 32);
            let (target, target_ty) =
                ensure_decl(module, "llvm.fshl.i64", i64_ty, &[i64_ty, i64_ty, i64_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                i64_ty,
                vec![arg!(0), arg!(0), Operand::constant(i64_ty, shift)],
                Some(old_result),
                FastMath::default(),
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if rest.starts_with("ptr.gen.to.") || (rest.starts_with("ptr.") && rest.contains(".to.gen"))
        {
            let cast = add_cast(
                module,
                item.function,
                item.block,
                CastOp::AddrSpaceCast,
                arg!(0),
                item.data.ret_ty,
                result,
            );
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[cast],
            );
            continue;
        }

        if rest.starts_with("ldg.global.") {
            let Some(old_result) = result else {
                continue;
            };
            // ConstantInt::getAlignValue: 0 means 1. C++ asserts on an
            // argument that is not a constant or not a power of two.
            let align = match int_value(module, arg!(1)) {
                Some(0) => 1,
                // Wider than 64 bits: getZExtValue asserts, and u64::MAX is
                // rejected below as not a power of two.
                Some(value) => u64::try_from(value).unwrap_or(u64::MAX),
                None => return Err(upgrade_error(&item.name, "takes a constant alignment")),
            };
            let align = upgrade_alignment(align, &item.name)?;
            let global_ptr_ty = module.types.pointer_in(1);
            let mut new_insts = Vec::new();
            let ptr = if arg!(0).ty == global_ptr_ty {
                arg!(0)
            } else {
                let cast = add_cast(
                    module,
                    item.function,
                    item.block,
                    CastOp::AddrSpaceCast,
                    arg!(0),
                    global_ptr_ty,
                    None,
                );
                let cast_local = module.functions[item.function]
                    .inst_result(cast)
                    .expect("global cast");
                new_insts.push(cast);
                Operand::local(global_ptr_ty, cast_local)
            };
            let load = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Load {
                    ty: item.data.ret_ty,
                    ptr,
                    align,
                    volatile: false,
                    ordering: AtomicOrdering::NotAtomic,
                    syncscope: SyncScope::System,
                }),
            );
            let node = module.add_metadata(Metadata::Node {
                distinct: false,
                operands: Vec::new(),
            });
            module.functions[item.function].inst_metadata.set_metadata(
                load,
                vec![MetadataAttachment {
                    kind: "invariant.load".to_string(),
                    node,
                }],
            );
            module.functions[item.function].set_inst_result(load, Some(old_result));
            module.functions[item.function].define_local(old_result, item.data.ret_ty, load);
            new_insts.push(load);
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &new_insts,
            );
            continue;
        }

        if rest.starts_with("atomic.load.")
            || (rest.starts_with("atomic.") && rest.contains(".gen."))
        {
            let Some(old_result) = result else {
                continue;
            };
            let value_ty = arg!(1).ty;
            // IRBuilder::CreateAtomicRMW without an alignment uses
            // DL.getTypeStoreSize of the value type.
            let size = module.type_store_size(value_ty);
            let gen_name = rest.strip_prefix("atomic.").unwrap_or(rest);
            let (op, scope_name, is_cas) = if rest.starts_with("atomic.load.inc.") {
                (AtomicRmwOp::UIncWrap, "device", false)
            } else if rest.starts_with("atomic.load.dec.") {
                (AtomicRmwOp::UDecWrap, "device", false)
            } else if rest.starts_with("atomic.load.add.") {
                (AtomicRmwOp::FAdd, "device", false)
            } else if gen_name.starts_with("add.gen.f") {
                (
                    AtomicRmwOp::FAdd,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("add.gen.i") {
                (
                    AtomicRmwOp::Add,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("exch.") {
                (
                    AtomicRmwOp::Xchg,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("max.") {
                (
                    AtomicRmwOp::Max,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("min.") {
                (
                    AtomicRmwOp::Min,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("inc.") {
                (
                    AtomicRmwOp::UIncWrap,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("dec.") {
                (
                    AtomicRmwOp::UDecWrap,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("and.") {
                (
                    AtomicRmwOp::And,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("or.") {
                (
                    AtomicRmwOp::Or,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("xor.") {
                (
                    AtomicRmwOp::Xor,
                    if rest.contains(".cta.") { "block" } else { "" },
                    false,
                )
            } else if gen_name.starts_with("cas.") {
                (
                    AtomicRmwOp::Xchg,
                    if rest.contains(".cta.") { "block" } else { "" },
                    true,
                )
            } else {
                continue;
            };
            let scope = sync_scope(module, scope_name, &item.name)?;
            if is_cas {
                let pair_ty = module.types.intern(Type::Struct {
                    fields: vec![value_ty, i1_ty],
                    packed: false,
                    name: None,
                });
                let cmpxchg = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::CmpXchg {
                        data: Box::new(CmpXchgData {
                            ptr: arg!(0),
                            cmp: arg!(1),
                            new: arg!(2),
                            align: upgrade_alignment(size, &item.name)?,
                            volatile: false,
                            success: AtomicOrdering::Monotonic,
                            failure: AtomicOrdering::Monotonic,
                            syncscope: scope,
                            weak: false,
                        }),
                    }),
                );
                let pair = fresh_local(module, item.function, pair_ty, cmpxchg);
                module.functions[item.function].set_inst_result(cmpxchg, Some(pair));
                let extract = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::ExtractValue {
                        aggregate: Operand::local(pair_ty, pair),
                        indices: Arc::from([0]),
                    }),
                );
                module.functions[item.function].set_inst_result(extract, Some(old_result));
                module.functions[item.function].define_local(old_result, value_ty, extract);
                retire.insert(item.callee);
                replace(
                    &mut module.functions[item.function],
                    item.block,
                    item.inst,
                    &[cmpxchg, extract],
                );
            } else {
                let rmw = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::AtomicRmw {
                        op,
                        elementwise: false,
                        ptr: arg!(0),
                        value: arg!(1),
                        align: upgrade_alignment(size, &item.name)?,
                        volatile: false,
                        ordering: AtomicOrdering::Monotonic,
                        syncscope: scope,
                    }),
                );
                module.functions[item.function].set_inst_result(rmw, Some(old_result));
                module.functions[item.function].define_local(old_result, value_ty, rmw);
                retire.insert(item.callee);
                replace(
                    &mut module.functions[item.function],
                    item.block,
                    item.inst,
                    &[rmw],
                );
            }
            continue;
        }

        if rest == "barrier0" || rest == "barrier.n" || rest == "bar.sync" {
            let arg = if rest == "barrier0" {
                Operand::constant(i32_ty, module.const_int(i32_ty, 0))
            } else {
                arg!(0)
            };
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.nvvm.barrier.cta.sync.aligned.all",
                void_ty,
                &[i32_ty],
                vec![arg],
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "barrier" {
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.nvvm.barrier.cta.sync.aligned.count",
                void_ty,
                &[i32_ty, i32_ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "barrier.sync" {
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.nvvm.barrier.cta.sync.all",
                void_ty,
                &[i32_ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "barrier.sync.cnt" {
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                "llvm.nvvm.barrier.cta.sync.count",
                void_ty,
                &[i32_ty, i32_ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "barrier0.popc" || rest == "barrier0.and" || rest == "barrier0.or" {
            let Some(old_result) = result else {
                continue;
            };
            let zero = Operand::constant(i32_ty, module.const_int(i32_ty, 0));
            let cmp = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::ICmp {
                    pred: IcmpPred::Ne,
                    samesign: false,
                    lhs: arg!(0),
                    rhs: zero,
                }),
            );
            let cmp_local = fresh_local(module, item.function, i1_ty, cmp);
            module.functions[item.function].set_inst_result(cmp, Some(cmp_local));
            let name = match rest {
                "barrier0.popc" => "llvm.nvvm.barrier.cta.red.popc.aligned.all",
                "barrier0.and" => "llvm.nvvm.barrier.cta.red.and.aligned.all",
                _ => "llvm.nvvm.barrier.cta.red.or.aligned.all",
            };
            let ret = if rest == "barrier0.popc" {
                i32_ty
            } else {
                i1_ty
            };
            let (target, target_ty) = ensure_decl(module, name, ret, &[i32_ty, i1_ty]);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                ret,
                vec![zero, Operand::local(i1_ty, cmp_local)],
                if rest == "barrier0.popc" {
                    Some(old_result)
                } else {
                    None
                },
                FastMath::default(),
            );
            let call_local = module.functions[item.function]
                .inst_result(call)
                .expect("barrier call");
            let mut new_insts = vec![cmp, call];
            if rest == "barrier0.popc" {
                // The call already defines the original result local.
            } else {
                let zext = add_cast(
                    module,
                    item.function,
                    item.block,
                    CastOp::ZExt,
                    Operand::local(i1_ty, call_local),
                    i32_ty,
                    Some(old_result),
                );
                new_insts.push(zext);
            }
            retire.insert(item.callee);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &new_insts,
            );
            continue;
        }

        if let Some(suffix) = rest.strip_prefix("ex2.approx.") {
            let name = match suffix {
                "f" => "llvm.nvvm.ex2.approx.f32",
                "d" => "llvm.nvvm.ex2.approx.f64",
                "f16x2" => "llvm.nvvm.ex2.approx.v2f16",
                "ftz.f" => "llvm.nvvm.ex2.approx.ftz.f32",
                _ => continue,
            };
            let ty = item.data.ret_ty;
            finish_call(
                module,
                item.function,
                item.block,
                item.inst,
                result,
                item.callee,
                name,
                ty,
                &[ty],
                args,
                FastMath::default(),
                false,
                &mut retire,
                &mut in_place,
            );
            continue;
        }

        if rest == "mapa.shared.cluster" {
            let Some(old_result) = result else {
                continue;
            };
            let cluster_ptr_ty = module.types.pointer_in(7);
            let old_ret = item.data.ret_ty;
            let params = vec![arg!(0).ty, i32_ty];
            let (target, target_ty) = ensure_decl(module, &item.name, cluster_ptr_ty, &params);
            in_place.insert(item.callee);
            let call = add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                cluster_ptr_ty,
                args,
                None,
                FastMath::default(),
            );
            let call_local = module.functions[item.function]
                .inst_result(call)
                .expect("mapa result");
            // C++ gives the call's name to the new call, not to the cast.
            let function = &mut module.functions[item.function];
            let name = function.local_name(old_result);
            let is_slot = function.local_name_is_slot(old_result);
            function.set_local_name(old_result, None);
            function.set_local_name_is_slot(old_result, true);
            function.set_local_name(call_local, name);
            function.set_local_name_is_slot(call_local, is_slot);
            let cast = add_cast(
                module,
                item.function,
                item.block,
                CastOp::AddrSpaceCast,
                Operand::local(cluster_ptr_ty, call_local),
                old_ret,
                Some(old_result),
            );
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call, cast],
            );
            continue;
        }

        if let Some(copy) = rest.strip_prefix("cp.async.bulk.") {
            let zero = Operand::constant(i32_ty, module.const_int(i32_ty, 0));
            let mut insts = Vec::with_capacity(2);
            // The destination of the cluster copies was in shared memory.
            let is_cta = copy == "global.to.shared.cta" || copy.starts_with("tensor.g2s.cta.");
            let first = arg!(0);
            if copy == "global.to.shared.cta" {
                arg!(5);
            }
            let mut call_args = args;
            if !is_cta && matches!(module.types.get(first.ty), Type::Pointer(3)) {
                let cluster_ptr_ty = module.types.pointer_in(7);
                let cast = add_cast(
                    module,
                    item.function,
                    item.block,
                    CastOp::AddrSpaceCast,
                    first,
                    cluster_ptr_ty,
                    None,
                );
                let local = module.functions[item.function]
                    .inst_result(cast)
                    .expect("cluster cast");
                call_args[0] = Operand::local(cluster_ptr_ty, local);
                insts.push(cast);
            }
            if copy == "global.to.shared.cta" {
                // Two counts of ignored bytes before the cache hint, and an
                // out-of-bounds flag after its own.
                call_args.splice(4..4, [zero, zero]);
                call_args.push(Operand::constant(i1_ty, module.const_int(i1_ty, 0)));
            }
            // What is missing now is the group and the valid pattern.
            let count = Intrinsic::lookup(&item.name).map_or(0, Intrinsic::param_count);
            while call_args.len() < count {
                call_args.push(zero);
            }
            let params: Vec<TypeId> = call_args.iter().map(|arg| arg.ty).collect();
            let (target, target_ty) = ensure_decl(module, &item.name, void_ty, &params);
            in_place.insert(item.callee);
            insts.push(add_call(
                module,
                item.function,
                item.block,
                target,
                target_ty,
                void_ty,
                call_args,
                None,
                FastMath::default(),
            ));
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &insts,
            );
            continue;
        }
    }

    for (function, local, ret_ty, name) in results {
        let ty = module.functions[function].local_type(local);
        if ty != ret_ty {
            let (ret_ty, ty) = (module.types.display(ret_ty), module.types.display(ty));
            return Err(upgrade_error(
                &name,
                &format!("returns {ret_ty}, but its upgrade produces {ty}"),
            ));
        }
    }

    module.flush_inst_replacements();
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in ids {
        if is_old(module, &module.functions[id]) && !in_place.contains(&id) {
            retire.insert(id);
        }
    }
    // Most modules have no old intrinsic to retire: scan for callers only
    // when one does.
    if !retire.is_empty() {
        let called = called_functions(module);
        let mut retire: Vec<FuncId> = retire.into_iter().collect();
        retire.sort_unstable();
        for id in retire {
            if !called.contains(&id) {
                declare_replacement(module, id);
            }
        }
    }
    Ok(())
}

/// Retires an old declaration without calls. One that a single intrinsic
/// replaces still becomes that one's declaration.
fn declare_replacement(module: &mut Module, id: FuncId) {
    let function = &module.functions[id];
    let name = module.name(function.name).to_string();
    let Type::Function { ret, params, .. } = module.types.get(function.ty).clone() else {
        return;
    };
    let rest = name.strip_prefix("llvm.nvvm.").unwrap_or(&name);
    if rest.starts_with("cp.async.bulk.") || rest == "mapa.shared.cluster" {
        // The one overload type is that of the multicast mask.
        let mask = [module.types.int(16)];
        let new = Intrinsic::lookup(&name).and_then(|intrinsic| {
            let overloads: &[TypeId] = if intrinsic.is_overloaded() {
                &mask
            } else {
                &[]
            };
            intrinsic.function_type(&mut module.types, overloads)
        });
        if let Some(new) = new {
            module.redeclare_function(id, new);
        }
        return;
    }
    let new = match rest {
        "brev32" | "brev64" => Some("llvm.bitreverse"),
        "clz.i" => Some("llvm.ctlz"),
        "popc.i" => Some("llvm.ctpop"),
        "max.s" | "max.i" | "max.ll" => Some("llvm.smax"),
        "max.us" | "max.ui" | "max.ull" => Some("llvm.umax"),
        "min.s" | "min.i" | "min.ll" => Some("llvm.smin"),
        "min.us" | "min.ui" | "min.ull" => Some("llvm.umin"),
        _ => None,
    };
    if let Some(new) = new {
        let mut params = vec![ret; params.len()];
        if rest == "clz.i" {
            params.push(module.types.int(1));
        }
        let new = format!("{new}.{}", crate::parser::mangle_type(&module.types, ret));
        let (new, _) = ensure_decl(module, &new, ret, &params);
        module.record_replacement(id, new, None);
    }
    module.retire_function(id);
}

#[cold]
pub(crate) fn missing_argument(name: &str, index: usize) -> Error {
    upgrade_error(
        name,
        &format!("has no argument {index}, which its upgrade reads"),
    )
}

#[cold]
pub(crate) fn upgrade_error(name: &str, what: &str) -> Error {
    Error::parse(format!("call to @{name} {what}"))
}

/// `Align(value)` in the C++ upgrade, which fails an assertion unless the
/// value is a power of two: for the atomics, a value type whose store size
/// is 0 or 3 bytes (divergence D-0004).
fn upgrade_alignment(value: u64, name: &str) -> Result<crate::inst::Alignment> {
    if value.is_power_of_two() {
        Ok(alignment(Some(value)))
    } else {
        Err(upgrade_error(
            name,
            &format!("upgrades to an alignment of {value}, which is not a power of two"),
        ))
    }
}
