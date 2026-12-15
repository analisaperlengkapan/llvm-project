//! Auto-upgrade for legacy AArch64 SVE tuple/load intrinsics.

use std::sync::Arc;

use llvm_rust_support::{FastHashSet, Symbol};

use crate::constant::ConstKind;
use crate::function::{BlockId, FuncId, Function, LOCAL_SLOT_PREFIX, LocalId, empty_attributes};
use crate::inst::{CallData, FastMath, InstKind, Instruction, TailKind};
use crate::module::Module;
use crate::parser::mangle_type;
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};

fn fresh_local(
    module: &mut Module,
    function: FuncId,
    ty: TypeId,
    inst: crate::inst::InstId,
) -> LocalId {
    let mut next = 0u32;
    for index in 0..module.functions[function].locals.len() as u32 {
        let Some(name) = module.functions[function].local_name(index) else {
            continue;
        };
        if let Some(slot) = module
            .name(name)
            .strip_prefix(LOCAL_SLOT_PREFIX)
            .and_then(|text| text.parse::<u32>().ok())
        {
            next = next.max(slot + 1);
        }
    }
    let symbol = module.intern(&format!("{LOCAL_SLOT_PREFIX}{next}"));
    let local = module.functions[function].add_local(Some(symbol), ty, inst);
    module.functions[function].set_local_name_is_slot(local, true);
    local
}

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

fn ensure_insert(module: &mut Module, dest: TypeId, elem: TypeId) -> (FuncId, TypeId) {
    let dest_name = mangle_type(&module.types, dest);
    let elem_name = mangle_type(&module.types, elem);
    let i64_ty = module.types.int(64);
    let name = format!("llvm.vector.insert.{dest_name}.{elem_name}");
    ensure_decl(module, &name, dest, &[dest, elem, i64_ty])
}

fn ensure_extract(module: &mut Module, ret: TypeId, source: TypeId) -> (FuncId, TypeId) {
    let ret_name = mangle_type(&module.types, ret);
    let source_name = mangle_type(&module.types, source);
    let i64_ty = module.types.int(64);
    let name = format!("llvm.vector.extract.{ret_name}.{source_name}");
    ensure_decl(module, &name, ret, &[source, i64_ty])
}

fn call_data(target: FuncId, target_ty: TypeId, ret: TypeId, args: Vec<Operand>) -> CallData {
    CallData {
        ret_ty: ret,
        fn_ty: target_ty,
        callee: Operand::function(target_ty, target),
        arg_attrs: vec![Arc::new(Vec::new()); args.len()],
        args,
        fastmath: FastMath::default(),
        calling_conv: 0,
        operand_bundles: Vec::new(),
        ret_attrs: empty_attributes(),
        attrs: empty_attributes(),
        attr_group: None,
    }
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

fn old_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("llvm.aarch64.sve.") else {
        return false;
    };
    if rest == "ld2.sret" || rest == "ld3.sret" || rest == "ld4.sret" {
        return true;
    }
    if let Some(ld) = rest.strip_prefix("ld") {
        let mut chars = ld.chars();
        if matches!(chars.next(), Some('2' | '3' | '4')) {
            let tail = chars.as_str();
            if tail.is_empty() || tail.starts_with(".nxv") {
                return true;
            }
        }
    }
    if rest == "bfdot.lane" || rest == "bfmlalb.lane" || rest == "bfmlalt.lane" || rest == "bfmmla"
    {
        return true;
    }
    if let Some(create) = rest.strip_prefix("tuple.create")
        && matches!(create.chars().next(), Some('2' | '3' | '4'))
    {
        return true;
    }
    rest.starts_with("tuple.get.") || rest.starts_with("tuple.set.")
}

fn ld_count(rest: &str) -> Option<usize> {
    let rest = rest.strip_prefix("ld")?;
    let n = match rest.chars().next()? {
        '2' => 2,
        '3' => 3,
        '4' => 4,
        _ => return None,
    };
    let tail = &rest[1..];
    (tail.is_empty() || tail.starts_with(".nxv") || tail.starts_with(".sret")).then_some(n)
}

pub(crate) fn upgrade_aarch64_intrinsics(module: &mut Module) {
    struct Work {
        function: FuncId,
        block: BlockId,
        inst: crate::inst::InstId,
        data: CallData,
        result: Option<LocalId>,
        name: String,
        tail: TailKind,
    }

    let mut work = Vec::new();
    let mut old_ids = FastHashSet::default();
    for (function_id, function) in module.functions.iter() {
        for (block_id, block) in function.blocks.iter() {
            for &inst_id in &block.insts {
                let InstKind::Call { tail, data } = &function.insts[inst_id].kind else {
                    continue;
                };
                let OperandKind::Function(callee) = data.callee.kind() else {
                    continue;
                };
                let name = module.name(module.functions[callee].name).to_string();
                if !old_name(&name) {
                    continue;
                }
                old_ids.insert(callee);
                work.push(Work {
                    function: function_id,
                    block: block_id,
                    inst: inst_id,
                    data: (**data).clone(),
                    result: function.inst_result(inst_id),
                    name,
                    tail: *tail,
                });
            }
        }
    }

    let i64_ty = module.types.int(64);
    let i32_ty = module.types.int(32);

    // C++ creates the insert declaration for tuple.set only after the rest of
    // the upgrade has run, so keep those items last to match its output order.
    work.sort_by_key(|item| item.name.starts_with("llvm.aarch64.sve.tuple.set."));
    for item in work {
        let name = item.name.as_str();
        let Some(rest) = name.strip_prefix("llvm.aarch64.sve.") else {
            continue;
        };

        if let Some(_n) = ld_count(rest)
            && rest.contains(".sret")
        {
            let (ret_ty, params) = match module.types.get(item.data.fn_ty) {
                Type::Function { ret, params, .. } => (*ret, params.clone()),
                _ => continue,
            };
            let Some(field_ty) = module
                .types
                .struct_body(ret_ty)
                .and_then(|(fields, _)| fields.first().copied())
            else {
                continue;
            };
            let ptr_ty = params
                .get(1)
                .copied()
                .unwrap_or_else(|| module.types.pointer());
            let field_name = mangle_type(&module.types, field_ty);
            let ptr_name = mangle_type(&module.types, ptr_ty);
            let base = name.strip_suffix(".sret").unwrap_or(name);
            let new_name = format!("{base}.sret.{field_name}.{ptr_name}");
            let (target, target_ty) = ensure_decl(module, &new_name, ret_ty, &params);
            let mut data = item.data.clone();
            data.fn_ty = target_ty;
            data.callee = Operand::function(target_ty, target);
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: item.tail,
                    data: Box::new(data),
                }),
            );
            if let Some(result) = item.result {
                module.functions[item.function].set_inst_result(call, Some(result));
                module.functions[item.function].define_local(result, ret_ty, call);
            }
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if let Some(n) = ld_count(rest)
            && !rest.contains(".sret")
        {
            let Some(result) = item.result else {
                continue;
            };
            let Some((elem_ty, _ret_len, _scalable)) = module.types.vector_info(item.data.ret_ty)
            else {
                continue;
            };
            let Some((pred_ty, ptr_ty)) = item
                .data
                .args
                .first()
                .map(|arg| arg.ty)
                .zip(item.data.args.get(1).map(|arg| arg.ty))
            else {
                continue;
            };
            let Some((_, pred_len, pred_scalable)) = module.types.vector_info(pred_ty) else {
                continue;
            };
            let field_ty = module.types.vector(elem_ty, pred_len, pred_scalable);
            let struct_ty = module.types.intern(Type::Struct {
                fields: vec![field_ty; n],
                packed: false,
                name: None,
            });
            let field_name = mangle_type(&module.types, field_ty);
            let ptr_name = mangle_type(&module.types, ptr_ty);
            let new_name = format!("llvm.aarch64.sve.ld{n}.sret.{field_name}.{ptr_name}");
            let (target, target_ty) = ensure_decl(module, &new_name, struct_ty, &[pred_ty, ptr_ty]);
            let mut data = item.data.clone();
            data.ret_ty = struct_ty;
            data.fn_ty = target_ty;
            data.callee = Operand::function(target_ty, target);
            data.args.truncate(2);
            data.arg_attrs = vec![Arc::new(Vec::new()); data.args.len()];
            data.attrs = empty_attributes();
            data.ret_attrs = empty_attributes();
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: TailKind::None,
                    data: Box::new(data),
                }),
            );
            let struct_local = fresh_local(module, item.function, struct_ty, call);
            module.functions[item.function].set_inst_result(call, Some(struct_local));
            let mut new_insts = vec![call];
            let mut aggregate =
                Operand::constant(item.data.ret_ty, module.const_poison(item.data.ret_ty));
            let (insert_target, insert_ty) = ensure_insert(module, item.data.ret_ty, field_ty);
            for index in 0..n {
                let extract = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::ExtractValue {
                        aggregate: Operand::local(struct_ty, struct_local),
                        indices: Box::new([index as u32]),
                    }),
                );
                let field_local = fresh_local(module, item.function, field_ty, extract);
                module.functions[item.function].set_inst_result(extract, Some(field_local));
                new_insts.push(extract);
                let index_const = module.const_int(i64_ty, (index as u128) * (pred_len as u128));
                let data = call_data(
                    insert_target,
                    insert_ty,
                    item.data.ret_ty,
                    vec![
                        aggregate,
                        Operand::local(field_ty, field_local),
                        Operand::constant(i64_ty, index_const),
                    ],
                );
                let insert = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::Call {
                        tail: TailKind::None,
                        data: Box::new(data),
                    }),
                );
                let local = if index + 1 == n {
                    result
                } else {
                    fresh_local(module, item.function, item.data.ret_ty, insert)
                };
                module.functions[item.function].set_inst_result(insert, Some(local));
                module.functions[item.function].define_local(local, item.data.ret_ty, insert);
                aggregate = Operand::local(item.data.ret_ty, local);
                new_insts.push(insert);
            }
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &new_insts,
            );
            continue;
        }

        if let Some(create) = rest.strip_prefix("tuple.create")
            && let Some(n) = match create.chars().next() {
                Some('2') => Some(2usize),
                Some('3') => Some(3),
                Some('4') => Some(4),
                _ => None,
            }
        {
            let Some(result) = item.result else {
                continue;
            };
            let Some((_, min_len, _)) = module.types.vector_info(item.data.ret_ty) else {
                continue;
            };
            let Some(first) = item.data.args.first() else {
                continue;
            };
            if item.data.args.len() < n {
                continue;
            }
            let field_ty = first.ty;
            let stride = min_len / n as u32;
            let (target, target_ty) = ensure_insert(module, item.data.ret_ty, field_ty);
            let mut aggregate =
                Operand::constant(item.data.ret_ty, module.const_poison(item.data.ret_ty));
            let mut new_insts = Vec::new();
            for index in 0..n {
                let index_const = module.const_int(i64_ty, (index as u128) * (stride as u128));
                let data = call_data(
                    target,
                    target_ty,
                    item.data.ret_ty,
                    vec![
                        aggregate,
                        item.data.args[index],
                        Operand::constant(i64_ty, index_const),
                    ],
                );
                let insert = module.functions[item.function].add_inst(
                    item.block,
                    Instruction::new(InstKind::Call {
                        tail: TailKind::None,
                        data: Box::new(data),
                    }),
                );
                let local = if index + 1 == n {
                    result
                } else {
                    fresh_local(module, item.function, item.data.ret_ty, insert)
                };
                module.functions[item.function].set_inst_result(insert, Some(local));
                module.functions[item.function].define_local(local, item.data.ret_ty, insert);
                aggregate = Operand::local(item.data.ret_ty, local);
                new_insts.push(insert);
            }
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &new_insts,
            );
            continue;
        }

        if rest.starts_with("tuple.get.") {
            let Some(result) = item.result else {
                continue;
            };
            let Some((_, min_len, _)) = module.types.vector_info(item.data.ret_ty) else {
                continue;
            };
            let Some(index) = item
                .data
                .args
                .get(1)
                .and_then(|arg| int_value(module, *arg))
            else {
                continue;
            };
            let source = item.data.args[0];
            let (target, target_ty) = ensure_extract(module, item.data.ret_ty, source.ty);
            let index_const = module.const_int(i64_ty, index * (min_len as u128));
            let data = call_data(
                target,
                target_ty,
                item.data.ret_ty,
                vec![source, Operand::constant(i64_ty, index_const)],
            );
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: TailKind::None,
                    data: Box::new(data),
                }),
            );
            module.functions[item.function].set_inst_result(call, Some(result));
            module.functions[item.function].define_local(result, item.data.ret_ty, call);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if rest.starts_with("tuple.set.") {
            let Some(result) = item.result else {
                continue;
            };
            let Some(value) = item.data.args.get(2).copied() else {
                continue;
            };
            let Some((_, min_len, _)) = module.types.vector_info(value.ty) else {
                continue;
            };
            let Some(index) = item
                .data
                .args
                .get(1)
                .and_then(|arg| int_value(module, *arg))
            else {
                continue;
            };
            let tuple = item.data.args[0];
            let (target, target_ty) = ensure_insert(module, tuple.ty, value.ty);
            let index_const = module.const_int(i64_ty, index * (min_len as u128));
            let data = call_data(
                target,
                target_ty,
                tuple.ty,
                vec![tuple, value, Operand::constant(i64_ty, index_const)],
            );
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: TailKind::None,
                    data: Box::new(data),
                }),
            );
            module.functions[item.function].set_inst_result(call, Some(result));
            module.functions[item.function].define_local(result, tuple.ty, call);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if rest == "bfdot.lane" || rest == "bfmlalb.lane" || rest == "bfmlalt.lane" {
            let Some(result) = item.result else {
                continue;
            };
            let Some(lane) = item
                .data
                .args
                .get(3)
                .and_then(|arg| int_value(module, *arg))
            else {
                continue;
            };
            let mut params: Vec<TypeId> = item.data.args.iter().map(|arg| arg.ty).collect();
            if params.len() < 4 {
                continue;
            }
            params[3] = i32_ty;
            let new_name = format!("{name}.v2");
            let (target, target_ty) = ensure_decl(module, &new_name, item.data.ret_ty, &params);
            let mut args = item.data.args.clone();
            args[3] = Operand::constant(i32_ty, module.const_int(i32_ty, lane));
            let mut data = item.data.clone();
            data.fn_ty = target_ty;
            data.callee = Operand::function(target_ty, target);
            data.args = args;
            data.arg_attrs = vec![Arc::new(Vec::new()); data.args.len()];
            data.attrs = empty_attributes();
            data.ret_attrs = empty_attributes();
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: TailKind::None,
                    data: Box::new(data),
                }),
            );
            module.functions[item.function].set_inst_result(call, Some(result));
            module.functions[item.function].define_local(result, item.data.ret_ty, call);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
            continue;
        }

        if rest == "bfmmla" {
            let Some(result) = item.result else {
                continue;
            };
            let Some(arg) = item.data.args.get(1) else {
                continue;
            };
            let ret_name = mangle_type(&module.types, item.data.ret_ty);
            let arg_name = mangle_type(&module.types, arg.ty);
            let new_name = format!("llvm.aarch64.sve.fmmla.{ret_name}.{arg_name}");
            let params: Vec<TypeId> = item.data.args.iter().map(|arg| arg.ty).collect();
            let (target, target_ty) = ensure_decl(module, &new_name, item.data.ret_ty, &params);
            let mut data = item.data.clone();
            data.fn_ty = target_ty;
            data.callee = Operand::function(target_ty, target);
            let call = module.functions[item.function].add_inst(
                item.block,
                Instruction::new(InstKind::Call {
                    tail: item.tail,
                    data: Box::new(data),
                }),
            );
            module.functions[item.function].set_inst_result(call, Some(result));
            module.functions[item.function].define_local(result, item.data.ret_ty, call);
            replace(
                &mut module.functions[item.function],
                item.block,
                item.inst,
                &[call],
            );
        }
    }

    for function in module.functions.values_mut() {
        function.flush_inst_replacements();
    }
    let called = called_functions(module);
    for id in old_ids {
        if !called.contains(&id) {
            module.retire_function(id);
        }
    }
}
