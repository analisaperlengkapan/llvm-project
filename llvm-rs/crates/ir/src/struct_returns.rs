//! Intrinsics declared to return a named or packed struct.
//!
//! An intrinsic returns a literal struct. For one that is declared with
//! another struct, `UpgradeIntrinsicFunction` of `llvm/lib/IR/AutoUpgrade.cpp`
//! makes a declaration with the literal one, and `UpgradeIntrinsicCall`
//! rebuilds the old struct from the fields that each call returns.

use std::sync::Arc;

use llvm_rust_support::FastHashMap;

use crate::constant::ConstId;
use crate::function::{BlockId, FuncId, empty_attributes};
use crate::inst::{
    AggregateIndices, CallData, FastMath, InsertValueData, InstId, InstKind, Instruction, TailKind,
};
use crate::intrinsic_types::Intrinsic;
use crate::module::Module;
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};

/// What a struct type becomes, and what rebuilds it.
#[derive(Clone)]
struct Upgrade {
    literal: TypeId,
    fields: Arc<[(TypeId, AggregateIndices)]>,
    poison: ConstId,
}

/// The upgrades of the struct types met so far.
type Upgrades = FastHashMap<TypeId, Option<Upgrade>>;

/// Gives every intrinsic that is declared to return a named or packed struct
/// the literal one.
pub fn upgrade_struct_returns(module: &mut Module) {
    let mut upgrades = Upgrades::default();
    let mut targets = Vec::new();
    for index in 0..module.functions.len() {
        let id = FuncId::from_raw(index as u32);
        if module.functions[id].is_declaration
            && returns_struct(module, id)
            && let Some((_, ty)) = literal_signature(module, &mut upgrades, module.functions[id].ty)
        {
            let (linkage, addrspace) =
                (module.functions[id].linkage, module.functions[id].addrspace);
            let declaration = module.redeclare_function(id, ty);
            declaration.linkage = linkage;
            declaration.addrspace = addrspace;
            targets.push(id);
        }
    }
    upgrade_calls(module, &mut upgrades, &targets);
}

/// The same for the calls of intrinsics that have no declaration: each call
/// stands for a declaration of its own.
pub(crate) fn upgrade_undeclared_struct_returns(
    module: &mut Module,
    undeclared: impl Iterator<Item = FuncId>,
) {
    let targets: Vec<FuncId> = undeclared
        .filter(|&id| returns_struct(module, id))
        .collect();
    upgrade_calls(module, &mut Upgrades::default(), &targets);
}

fn returns_struct(module: &Module, id: FuncId) -> bool {
    Intrinsic::lookup(module.name(module.functions[id].name)).is_some_and(Intrinsic::returns_struct)
}

fn upgrade_calls(module: &mut Module, upgrades: &mut Upgrades, targets: &[FuncId]) {
    if targets.is_empty() {
        return;
    }
    let mut is_target = vec![false; module.functions.len()];
    for id in targets {
        is_target[id.index()] = true;
    }
    let mut calls: Vec<(BlockId, InstId, FuncId)> = Vec::new();
    for index in 0..module.functions.len() {
        let id = FuncId::from_raw(index as u32);
        calls.clear();
        for (block_id, block) in module.functions[id].blocks.iter() {
            for &inst in &block.insts {
                if let InstKind::Call { data, .. } = &module.functions[id].insts[inst].kind
                    && let OperandKind::Function(callee) = data.callee.kind()
                    && is_target[callee.index()]
                {
                    calls.push((block_id, inst, callee));
                }
            }
        }
        for &(block, inst, callee) in &calls {
            let InstKind::Call { data, .. } = &module.functions[id].insts[inst].kind else {
                continue;
            };
            let old_ret = data.ret_ty;
            if let Some((upgrade, fn_ty)) = literal_signature(module, upgrades, data.fn_ty) {
                rebuild_result(module, (id, block, inst), callee, fn_ty, old_ret, &upgrade);
            }
        }
        if !calls.is_empty() {
            module.functions[id].flush_inst_replacements();
        }
    }
}

/// The type of an intrinsic with the literal form of the struct it returns,
/// if it returns another one.
fn literal_signature(
    module: &mut Module,
    upgrades: &mut Upgrades,
    fn_ty: TypeId,
) -> Option<(Upgrade, TypeId)> {
    if !module.types.is_valid(fn_ty) {
        return None;
    }
    let Type::Function { ret, .. } = module.types.get(fn_ty) else {
        return None;
    };
    let ret = *ret;
    let upgrade = upgrades
        .entry(ret)
        .or_insert_with(|| upgrade_struct(module, ret))
        .clone()?;
    let Type::Function {
        params, varargs, ..
    } = module.types.get(fn_ty)
    else {
        return None;
    };
    let (params, varargs) = (params.clone(), *varargs);
    let ty = module.types.function(upgrade.literal, params, varargs);
    Some((upgrade, ty))
}

fn upgrade_struct(module: &mut Module, ty: TypeId) -> Option<Upgrade> {
    let fields = match module.types.get(ty) {
        Type::Struct {
            fields,
            packed,
            name,
        } if (*packed || name.is_some()) && !fields.is_empty() => fields.clone(),
        _ => return None,
    };
    let places = fields
        .iter()
        .enumerate()
        .map(|(index, &field)| (field, Arc::from([index as u32])))
        .collect();
    Some(Upgrade {
        literal: module.types.intern(Type::Struct {
            fields,
            packed: false,
            name: None,
        }),
        fields: places,
        poison: module.const_poison(ty),
    })
}

/// Replaces a call with one that returns the literal struct, and moves each
/// field to the struct that the old call returned. The new call keeps the
/// attributes and the location, and no more, as `IRBuilder` makes it.
fn rebuild_result(
    module: &mut Module,
    (caller, block, old): (FuncId, BlockId, InstId),
    callee: FuncId,
    fn_ty: TypeId,
    old_ret: TypeId,
    upgrade: &Upgrade,
) {
    let function = &mut module.functions[caller];
    let InstKind::Call { data, .. } = &mut function.insts[old].kind else {
        return;
    };
    let data = CallData {
        ret_ty: upgrade.literal,
        fn_ty,
        callee: Operand::function(fn_ty, callee),
        args: std::mem::take(&mut data.args),
        arg_attrs: std::mem::take(&mut data.arg_attrs),
        ret_attrs: std::mem::replace(&mut data.ret_attrs, empty_attributes()),
        attrs: std::mem::replace(&mut data.attrs, empty_attributes()),
        attr_group: data.attr_group,
        fastmath: FastMath::default(),
        calling_conv: 0,
        operand_bundles: Vec::new(),
    };
    let result = function.inst_result(old);
    let location = function.inst_metadata.debug_loc(old);
    let records = function.inst_metadata.debug_records(old).to_vec();
    let mut new = Vec::with_capacity(1 + 2 * upgrade.fields.len());
    let mut add = |module: &mut Module, kind: InstKind| {
        let function = &mut module.functions[caller];
        let inst = function.add_inst(block, Instruction::new(kind));
        function.inst_metadata.set_debug_loc(inst, location);
        new.push(inst);
        inst
    };
    let define = |module: &mut Module, inst: InstId, ty: TypeId| {
        let local = module.fresh_local(caller, ty, inst);
        module.functions[caller].set_inst_result(inst, Some(local));
        Operand::local(ty, local)
    };
    let call = add(
        module,
        InstKind::Call {
            tail: TailKind::None,
            data: Box::new(data),
        },
    );
    if !records.is_empty() {
        module.functions[caller]
            .inst_metadata
            .set_debug_records(call, records);
    }
    let aggregate = define(module, call, upgrade.literal);
    let mut rebuilt = Operand::constant(old_ret, upgrade.poison);
    for (index, (field, place)) in upgrade.fields.iter().enumerate() {
        let extract = add(
            module,
            InstKind::ExtractValue {
                aggregate,
                indices: Arc::clone(place),
            },
        );
        let value = define(module, extract, *field);
        let insert = add(
            module,
            InstKind::InsertValue {
                data: Box::new(InsertValueData {
                    aggregate: rebuilt,
                    value,
                    indices: Arc::clone(place),
                }),
            },
        );
        match result {
            // The last one takes the place of the old call's result, but not
            // its name.
            Some(result) if index + 1 == upgrade.fields.len() => {
                let function = &mut module.functions[caller];
                function.set_inst_result(insert, Some(result));
                function.define_local(result, old_ret, insert);
                function.set_local_name(result, None);
            }
            _ => rebuilt = define(module, insert, old_ret),
        }
    }
    let function = &mut module.functions[caller];
    let original_len = function.blocks[block].insts.len() - new.len();
    function.defer_inst_replacement(block, original_len, old, &new);
    function.set_inst_result(old, None);
    function.inst_metadata.clear(old);
}
