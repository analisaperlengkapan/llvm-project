//! Deterministic textual LLVM IR printer.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::constant::{ConstExpr, ConstId, ConstKind, Constant};
use crate::function::{BlockId, FuncId, Function};
use crate::inst::{
    Attribute, CallData, CmpXchgData, FastMath, InsertValueData, InstKind, Instruction, IntFlags,
    LandingPadClause, TailKind,
};
use crate::linkage::{Linkage, Visibility};
use crate::module::{Global, GlobalId, GlobalKind, Module};
use crate::names::{quote_name, write_name, write_quoted_bytes};
use crate::ty::{FloatKind, Type, TypeId, write_type};
use crate::value::{Operand, OperandKind};

/// Prints a module in canonical textual form.
pub fn print_module(module: &Module) -> String {
    let instruction_count: usize = module
        .functions
        .iter()
        .map(|(_, function)| function.insts.len())
        .sum();
    let mut out = String::with_capacity(
        instruction_count.saturating_mul(48)
            + module.globals.len().saturating_mul(64)
            + module.named_types.len().saturating_mul(32)
            + 4096,
    );
    if let Some(value) = &module.source_filename {
        out.push_str("source_filename = ");
        write_quoted_bytes(&mut out, value.as_bytes());
        out.push('\n');
    }
    if let Some(value) = &module.data_layout {
        out.push_str("target datalayout = ");
        write_quoted_bytes(&mut out, value.as_bytes());
        out.push('\n');
    }
    if let Some(value) = &module.target_triple {
        out.push_str("target triple = ");
        write_quoted_bytes(&mut out, value.as_bytes());
        out.push('\n');
    }
    if module.source_filename.is_some()
        || module.data_layout.is_some()
        || module.target_triple.is_some()
    {
        out.push('\n');
    }

    for &id in &module.named_types {
        if !module.types.is_defined(id) {
            continue;
        }
        let name = module.types.name(id).unwrap_or("anonymous");
        if module.types.is_opaque(id) {
            let _ = writeln!(out, "%{} = type opaque", quote_name(name));
            continue;
        }
        let (fields, packed) = module.types.struct_body(id).unwrap_or((&[], false));
        let _ = writeln!(
            out,
            "%{} = type {}",
            quote_name(name),
            struct_body(module, fields, packed)
        );
    }
    if !module.named_types.is_empty() {
        out.push('\n');
    }

    for comdat_id in module.used_comdats() {
        let Some(comdat) = module.comdat_at(comdat_id) else {
            continue;
        };
        let _ = writeln!(
            out,
            "${} = comdat {}",
            quote_name(module.name(comdat.name)),
            comdat.selection.as_str()
        );
        out.push('\n');
    }

    let globals = module.ordered_globals();
    for id in &globals {
        print_global(module, *id, &module.globals[*id], &mut out);
    }
    let aliases = module.ordered_aliases();
    if !globals.is_empty() && !aliases.is_empty() {
        out.push('\n');
    }
    for id in &aliases {
        print_global(module, *id, &module.globals[*id], &mut out);
    }
    let ifuncs = module.ordered_ifuncs();
    if !aliases.is_empty() && !ifuncs.is_empty() {
        out.push('\n');
    }
    for id in &ifuncs {
        print_global(module, *id, &module.globals[*id], &mut out);
    }
    if !globals.is_empty() || !aliases.is_empty() || !ifuncs.is_empty() {
        out.push('\n');
    }

    let mut first_function = true;
    for id in module.ordered_functions() {
        let function = &module.functions[id];
        if !first_function {
            out.push('\n');
        }
        first_function = false;
        print_function(module, id, function, &mut out);
    }

    if !module.attr_groups.is_empty() {
        out.push('\n');
        for (group, text) in &module.attr_groups {
            let _ = writeln!(out, "attributes #{group} = {{ {text} }}");
        }
    }
    out
}

fn struct_body(module: &Module, fields: &[TypeId], packed: bool) -> String {
    let mut out = String::new();
    out.push_str(if packed { "<{ " } else { "{ " });
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_type(&mut out, &module.types, *field);
    }
    out.push_str(if packed { " }>" } else { " }" });
    out
}

fn write_declared_name(out: &mut String, name: &str) {
    if !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()) {
        out.push('"');
        out.push_str(name);
        out.push('"');
    } else {
        let _ = write_name(out, name);
    }
}

fn write_global_name(out: &mut String, module: &Module, id: GlobalId) {
    if module.is_unnamed_global(id) {
        if let Some(slot) = module.unnamed_global_slot(id) {
            write_i128(out, i128::from(slot));
        } else {
            out.push_str(module.name(module.globals[id].name));
        }
        return;
    }
    write_declared_name(out, module.name(module.globals[id].name));
}

fn write_function_name(out: &mut String, module: &Module, id: FuncId) {
    if module.is_unnamed_function(id) {
        if let Some(slot) = module.unnamed_function_slot(id) {
            write_i128(out, i128::from(slot));
        } else {
            out.push_str(module.name(module.functions[id].name));
        }
        return;
    }
    write_declared_name(out, module.name(module.functions[id].name));
}

fn print_global(module: &Module, id: GlobalId, global: &Global, out: &mut String) {
    out.push('@');
    write_global_name(out, module, id);
    out.push_str(" = ");
    if global.linkage != Linkage::External {
        out.push_str(global.linkage.as_str());
        out.push(' ');
    }
    if global.visibility != Visibility::Default {
        out.push_str(global.visibility.as_str());
        out.push(' ');
    }
    if global.dso_local
        && !global.visibility.implies_dso_local()
        && !matches!(global.linkage, Linkage::Private | Linkage::Internal)
    {
        out.push_str("dso_local ");
    }
    if global.tls_model.is_thread_local() {
        out.push_str(global.tls_model.as_str());
        out.push(' ');
    }
    if global.local_unnamed_addr {
        out.push_str("local_unnamed_addr ");
    } else if global.unnamed_addr {
        out.push_str("unnamed_addr ");
    }
    if global.kind.is_alias() {
        out.push_str(if global.kind == GlobalKind::IFunc {
            "ifunc "
        } else {
            "alias "
        });
        write_type(out, &module.types, global.ty);
        if let Some(init) = global.init {
            let aliasee = module.constant(init);
            out.push_str(", ");
            if !matches!(aliasee.kind, ConstKind::Expr(_)) {
                write_type(out, &module.types, aliasee.ty);
                out.push(' ');
            }
            write_constant(module, init, out);
        }
        out.push('\n');
        return;
    }
    if global.init.is_none() && global.linkage == Linkage::External {
        out.push_str("external ");
    }
    out.push_str(if global.is_const {
        "constant "
    } else {
        "global "
    });
    write_type(out, &module.types, global.ty);
    if let Some(init) = global.init {
        out.push(' ');
        write_constant(module, init, out);
    }
    if let Some(section) = &global.section {
        out.push_str(", section ");
        write_quoted_bytes(out, section.as_bytes());
    }
    if let Some(comdat) = global.comdat {
        out.push_str(", comdat");
        if module.name(comdat) != module.name(global.name) {
            out.push_str("($");
            out.push_str(&quote_name(module.name(comdat)));
            out.push(')');
        }
    }
    if let Some(align) = global.align {
        out.push_str(", align ");
        write_i128(out, i128::from(align));
    }
    out.push('\n');
}

fn print_function(module: &Module, id: FuncId, function: &Function, out: &mut String) {
    let Some((ret, params, varargs)) = module.function_type(id) else {
        return;
    };
    out.push_str(if function.is_declaration {
        "declare "
    } else {
        "define "
    });
    if function.linkage != Linkage::External {
        out.push_str(function.linkage.as_str());
        out.push(' ');
    }
    if function.visibility != Visibility::Default {
        out.push_str(function.visibility.as_str());
        out.push(' ');
    }
    if function.dso_local
        && !function.visibility.implies_dso_local()
        && !matches!(function.linkage, Linkage::Private | Linkage::Internal)
    {
        out.push_str("dso_local ");
    }
    for attr in function.ret_attrs.iter() {
        out.push_str(&attr.0);
        out.push(' ');
    }
    write_type(out, &module.types, ret);
    out.push_str(" @");
    write_function_name(out, module, id);
    out.push('(');
    for (index, param) in function.params.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_type(out, &module.types, param.ty);
        for attr in param.attrs.iter() {
            out.push(' ');
            out.push_str(&attr.0);
        }
        if let Some(name) = param.name {
            out.push_str(" %");
            let _ = write_name(out, module.name(name));
        }
    }
    if varargs {
        if !params.is_empty() {
            out.push_str(", ");
        }
        out.push_str("...");
    }
    out.push(')');
    if function.local_unnamed_addr {
        out.push_str(" local_unnamed_addr");
    } else if function.unnamed_addr {
        out.push_str(" unnamed_addr");
    }
    if let Some(comdat) = function.comdat {
        out.push_str(" comdat");
        if module.name(comdat) != module.name(function.name) {
            out.push_str("($");
            out.push_str(&quote_name(module.name(comdat)));
            out.push(')');
        }
    }
    if let Some(align) = function.align {
        out.push_str(" align ");
        write_i128(out, i128::from(align));
    }
    for attr in function.attrs.iter() {
        out.push(' ');
        out.push_str(&attr.0);
    }
    if let Some(personality) = function.personality {
        out.push_str(" personality ");
        write_operand(module, function, personality, out);
    }
    if function.is_declaration {
        out.push('\n');
        return;
    }
    out.push_str(" {\n");
    for (index, (block_id, block)) in function.blocks_in_order().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match block.name {
            Some(name) if index > 0 || module.name(name) != "0" => {
                let _ = write_name(out, module.name(name));
                out.push_str(":\n");
            }
            Some(_) => {}
            None if index > 0 => {
                let _ = writeln!(out, "{index}:");
            }
            None => {}
        }
        for &inst_id in &block.insts {
            out.push_str("  ");
            let inst = &function.insts[inst_id];
            if let Some(result) = inst.result {
                let name = function
                    .local_name(result)
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                out.push('%');
                let _ = write_name(out, name);
                out.push_str(" = ");
            }
            write_instruction(module, function, inst, block_id, out);
            out.push('\n');
        }
    }
    out.push_str("}\n");
}

fn write_instruction(
    module: &Module,
    function: &Function,
    inst: &Instruction,
    _block: BlockId,
    out: &mut String,
) {
    match &inst.kind {
        InstKind::Binary {
            op,
            flags,
            fastmath,
            lhs,
            rhs,
        } => {
            out.push_str(op.as_str());
            write_int_flags(*flags, out);
            write_fastmath(*fastmath, out);
            out.push(' ');
            write_operand(module, function, *lhs, out);
            out.push_str(", ");
            write_value(module, function, *rhs, out);
        }
        InstKind::FNeg { flags, value } => {
            out.push_str("fneg");
            write_fastmath(*flags, out);
            out.push(' ');
            write_operand(module, function, *value, out);
        }
        InstKind::ICmp { pred, lhs, rhs } => {
            out.push_str("icmp ");
            out.push_str(pred.as_str());
            out.push(' ');
            write_operand(module, function, *lhs, out);
            out.push_str(", ");
            write_value(module, function, *rhs, out);
        }
        InstKind::FCmp {
            pred,
            flags,
            lhs,
            rhs,
        } => {
            out.push_str("fcmp");
            write_fastmath(*flags, out);
            out.push(' ');
            out.push_str(pred.as_str());
            out.push(' ');
            write_operand(module, function, *lhs, out);
            out.push_str(", ");
            write_value(module, function, *rhs, out);
        }
        InstKind::Alloca {
            elem_ty,
            count,
            align,
        } => {
            out.push_str("alloca ");
            write_type(out, &module.types, *elem_ty);
            if let Some(count) = count {
                out.push_str(", ");
                write_operand(module, function, *count, out);
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(*align));
            }
        }
        InstKind::Load {
            ty,
            ptr,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("load ");
            if ordering.is_atomic() {
                out.push_str("atomic ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_type(out, &module.types, *ty);
            out.push_str(", ");
            write_operand(module, function, *ptr, out);
            if ordering.is_atomic() {
                out.push(' ');
                if *syncscope == crate::inst::SyncScope::SingleThread {
                    out.push_str("syncscope(\"singlethread\") ");
                }
                out.push_str(ordering.as_str());
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(*align));
            }
        }
        InstKind::Store {
            value,
            ptr,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("store ");
            if ordering.is_atomic() {
                out.push_str("atomic ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_operand(module, function, *value, out);
            out.push_str(", ");
            write_operand(module, function, *ptr, out);
            if ordering.is_atomic() {
                out.push(' ');
                if *syncscope == crate::inst::SyncScope::SingleThread {
                    out.push_str("syncscope(\"singlethread\") ");
                }
                out.push_str(ordering.as_str());
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(*align));
            }
        }
        InstKind::AtomicRmw {
            op,
            ptr,
            value,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("atomicrmw ");
            if *volatile {
                out.push_str("volatile ");
            }
            out.push_str(op.as_str());
            out.push(' ');
            write_operand(module, function, *ptr, out);
            out.push_str(", ");
            write_operand(module, function, *value, out);
            out.push(' ');
            if *syncscope == crate::inst::SyncScope::SingleThread {
                out.push_str("syncscope(\"singlethread\") ");
            }
            out.push_str(ordering.as_str());
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(*align));
            }
        }
        InstKind::CmpXchg { data } => {
            let CmpXchgData {
                ptr,
                cmp,
                new,
                align,
                volatile,
                success,
                failure,
                syncscope,
                weak,
            } = &**data;
            out.push_str("cmpxchg ");
            if *weak {
                out.push_str("weak ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_operand(module, function, *ptr, out);
            out.push_str(", ");
            write_operand(module, function, *cmp, out);
            out.push_str(", ");
            write_operand(module, function, *new, out);
            out.push(' ');
            if *syncscope == crate::inst::SyncScope::SingleThread {
                out.push_str("syncscope(\"singlethread\") ");
            }
            out.push_str(success.as_str());
            out.push(' ');
            out.push_str(failure.as_str());
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(*align));
            }
        }
        InstKind::Gep {
            inbounds,
            source_ty,
            ptr,
            indices,
        } => {
            out.push_str("getelementptr ");
            if *inbounds {
                out.push_str("inbounds ");
            }
            write_type(out, &module.types, *source_ty);
            out.push_str(", ");
            write_operand(module, function, *ptr, out);
            for index in indices {
                out.push_str(", ");
                write_operand(module, function, index.value, out);
            }
        }
        InstKind::Call { tail, data } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                ret_attrs,
                attrs,
            } = &**data;
            write_call(
                module, function, *tail, "call", *ret_ty, *fn_ty, *callee, args, arg_attrs,
                *fastmath, ret_attrs, attrs, out,
            );
        }
        InstKind::CallBr {
            data,
            default_dest,
            indirect_dests,
        } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                ret_attrs,
                attrs,
            } = &**data;
            write_call(
                module,
                function,
                TailKind::None,
                "callbr",
                *ret_ty,
                *fn_ty,
                *callee,
                args,
                arg_attrs,
                *fastmath,
                ret_attrs,
                attrs,
                out,
            );
            out.push_str(" to label %");
            let label = function
                .blocks
                .get(*default_dest)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let _ = write_name(out, label);
            out.push_str(" [");
            for (index, destination) in indirect_dests.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                let label = function
                    .blocks
                    .get(*destination)
                    .name
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                let _ = write_name(out, label);
            }
            out.push(']');
        }
        InstKind::Invoke {
            data,
            normal_dest,
            unwind_dest,
        } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                ret_attrs,
                attrs,
            } = &**data;
            write_call(
                module,
                function,
                TailKind::None,
                "invoke",
                *ret_ty,
                *fn_ty,
                *callee,
                args,
                arg_attrs,
                *fastmath,
                ret_attrs,
                attrs,
                out,
            );
            out.push_str(" to label %");
            let normal = function
                .blocks
                .get(*normal_dest)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let _ = write_name(out, normal);
            out.push_str(" unwind label %");
            let unwind = function
                .blocks
                .get(*unwind_dest)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let _ = write_name(out, unwind);
        }
        InstKind::LandingPad {
            ty,
            cleanup,
            clauses,
        } => {
            out.push_str("landingpad ");
            write_type(out, &module.types, *ty);
            if *cleanup {
                out.push_str(" cleanup");
            }
            for (clause, value) in clauses {
                out.push_str(match clause {
                    LandingPadClause::Catch => " catch ",
                    LandingPadClause::Filter => " filter ",
                });
                write_operand(module, function, *value, out);
            }
        }
        InstKind::Resume { value } => {
            out.push_str("resume ");
            write_operand(module, function, *value, out);
        }
        InstKind::CatchSwitch {
            parent_pad,
            handlers,
            unwind_dest,
        } => {
            out.push_str("catchswitch ");
            write_parent_pad(module, function, *parent_pad, out);
            out.push_str(" [");
            for (index, handler) in handlers.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                let label = function
                    .blocks
                    .get(*handler)
                    .name
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                let _ = write_name(out, label);
            }
            out.push(']');
            write_unwind_dest(module, function, *unwind_dest, out);
        }
        InstKind::CatchPad { parent_pad, args } => {
            out.push_str("catchpad ");
            write_parent_pad(module, function, *parent_pad, out);
            write_pad_args(module, function, args, out);
        }
        InstKind::CleanupPad { parent_pad, args } => {
            out.push_str("cleanuppad ");
            write_parent_pad(module, function, *parent_pad, out);
            write_pad_args(module, function, args, out);
        }
        InstKind::CatchRet {
            catch_pad,
            successor,
        } => {
            out.push_str("catchret from ");
            write_value(module, function, *catch_pad, out);
            out.push_str(" to label %");
            let label = function
                .blocks
                .get(*successor)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let _ = write_name(out, label);
        }
        InstKind::CleanupRet {
            cleanup_pad,
            unwind_dest,
        } => {
            out.push_str("cleanupret from ");
            write_value(module, function, *cleanup_pad, out);
            write_unwind_dest(module, function, *unwind_dest, out);
        }
        InstKind::Phi { incoming } => {
            out.push_str("phi ");
            if let Some((first, _)) = incoming.first() {
                write_type(out, &module.types, first.ty);
                out.push(' ');
            }
            for (index, (value, block)) in incoming.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str("[ ");
                write_value(module, function, *value, out);
                let label = function
                    .blocks
                    .get(*block)
                    .name
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                out.push_str(", %");
                let _ = write_name(out, label);
                out.push_str(" ]");
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            fastmath,
        } => {
            out.push_str("select");
            write_fastmath(*fastmath, out);
            out.push(' ');
            write_operand(module, function, *cond, out);
            out.push_str(", ");
            write_operand(module, function, *on_true, out);
            out.push_str(", ");
            write_operand(module, function, *on_false, out);
        }
        InstKind::Cast { op, value, to } => {
            out.push_str(op.as_str());
            out.push(' ');
            write_operand(module, function, *value, out);
            out.push_str(" to ");
            write_type(out, &module.types, *to);
        }
        InstKind::Ret { value } => {
            out.push_str("ret ");
            if let Some(value) = value {
                write_operand(module, function, *value, out);
            } else {
                out.push_str("void");
            }
        }
        InstKind::Br { dest } => {
            let label = function
                .blocks
                .get(*dest)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            out.push_str("br label %");
            let _ = write_name(out, label);
        }
        InstKind::CondBr {
            cond,
            then_block,
            else_block,
        } => {
            out.push_str("br ");
            write_operand(module, function, *cond, out);
            out.push_str(", ");
            let then_label = function
                .blocks
                .get(*then_block)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let else_label = function
                .blocks
                .get(*else_block)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            out.push_str("label %");
            let _ = write_name(out, then_label);
            out.push_str(", label %");
            let _ = write_name(out, else_label);
        }
        InstKind::Switch {
            value,
            default,
            cases,
        } => {
            out.push_str("switch ");
            write_operand(module, function, *value, out);
            let default_label = function
                .blocks
                .get(*default)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            out.push_str(", label %");
            let _ = write_name(out, default_label);
            out.push_str(" [");
            if !cases.is_empty() {
                out.push(' ');
            }
            for (index, (case, block)) in cases.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                let constant = module.constant(*case);
                write_type(out, &module.types, constant.ty);
                out.push(' ');
                write_constant(module, *case, out);
                let label = function
                    .blocks
                    .get(*block)
                    .name
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                out.push_str(", label %");
                let _ = write_name(out, label);
            }
            if !cases.is_empty() {
                out.push(' ');
            }
            out.push(']');
        }
        InstKind::ExtractValue { aggregate, indices } => {
            out.push_str("extractvalue ");
            write_operand(module, function, *aggregate, out);
            for index in indices {
                out.push_str(", ");
                write_i128(out, i128::from(*index));
            }
        }
        InstKind::InsertValue { data } => {
            let InsertValueData {
                aggregate,
                value,
                indices,
            } = &**data;
            out.push_str("insertvalue ");
            write_operand(module, function, *aggregate, out);
            out.push_str(", ");
            write_operand(module, function, *value, out);
            for index in indices {
                out.push_str(", ");
                write_i128(out, i128::from(*index));
            }
        }
        InstKind::ExtractElement { vector, index } => {
            out.push_str("extractelement ");
            write_operand(module, function, *vector, out);
            out.push_str(", ");
            write_operand(module, function, *index, out);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            out.push_str("insertelement ");
            write_operand(module, function, *vector, out);
            out.push_str(", ");
            write_operand(module, function, *value, out);
            out.push_str(", ");
            write_operand(module, function, *index, out);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            out.push_str("shufflevector ");
            write_operand(module, function, *first, out);
            out.push_str(", ");
            write_operand(module, function, *second, out);
            out.push_str(", ");
            write_operand(module, function, *mask, out);
        }
        InstKind::Freeze { value } => {
            out.push_str("freeze ");
            write_operand(module, function, *value, out);
        }
        InstKind::Fence {
            ordering,
            syncscope,
        } => {
            out.push_str("fence ");
            if *syncscope == crate::inst::SyncScope::SingleThread {
                out.push_str("syncscope(\"singlethread\") ");
            }
            out.push_str(ordering.as_str());
        }
        InstKind::VaArg { list, ty } => {
            out.push_str("va_arg ");
            write_operand(module, function, *list, out);
            out.push_str(", ");
            write_type(out, &module.types, *ty);
        }
        InstKind::IndirectBr {
            address,
            destinations,
        } => {
            out.push_str("indirectbr ");
            write_operand(module, function, *address, out);
            out.push_str(", [");
            for (index, destination) in destinations.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                let label = function
                    .blocks
                    .get(*destination)
                    .name
                    .map(|name| module.name(name))
                    .unwrap_or("0");
                let _ = write_name(out, label);
            }
            out.push(']');
        }
        InstKind::Unreachable => out.push_str("unreachable"),
    }
}

#[allow(clippy::too_many_arguments)]
fn write_call(
    module: &Module,
    function: &Function,
    tail: TailKind,
    mnemonic: &str,
    ret_ty: TypeId,
    fn_ty: TypeId,
    callee: Operand,
    args: &[Operand],
    arg_attrs: &[Arc<Vec<Attribute>>],
    fastmath: FastMath,
    ret_attrs: &[Attribute],
    attrs: &[Attribute],
    out: &mut String,
) {
    out.push_str(tail.prefix());
    out.push_str(mnemonic);
    write_fastmath(fastmath, out);
    out.push(' ');
    for attr in attrs.iter().filter(|attr| is_calling_convention(attr)) {
        out.push_str(&attr.0);
        out.push(' ');
    }
    for attr in ret_attrs {
        out.push_str(&attr.0);
        out.push(' ');
    }
    let ty = match module.types.get(fn_ty) {
        Type::Function { varargs: true, .. } => fn_ty,
        _ => ret_ty,
    };
    write_type(out, &module.types, ty);
    out.push(' ');
    write_callee(module, function, callee, out);
    out.push('(');
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_type(out, &module.types, arg.ty);
        out.push(' ');
        if let Some(attrs) = arg_attrs.get(index) {
            for attr in attrs.iter() {
                out.push_str(&attr.0);
                out.push(' ');
            }
        }
        write_value(module, function, *arg, out);
    }
    out.push(')');
    for attr in attrs.iter().filter(|attr| !is_calling_convention(attr)) {
        out.push(' ');
        out.push_str(&attr.0);
    }
}

fn write_callee(module: &Module, function: &Function, operand: Operand, out: &mut String) {
    match operand.kind {
        OperandKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, id);
        }
        OperandKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, id);
        }
        OperandKind::Local(id) => {
            let name = function
                .local_name(id)
                .map(|name| module.name(name))
                .unwrap_or("0");
            out.push('%');
            let _ = write_name(out, name);
        }
        OperandKind::Const(id) => write_constant(module, id, out),
    }
}

fn write_parent_pad(
    module: &Module,
    function: &Function,
    parent_pad: Option<Operand>,
    out: &mut String,
) {
    out.push_str("within ");
    match parent_pad {
        Some(parent_pad) => write_value(module, function, parent_pad, out),
        None => out.push_str("none"),
    }
}

fn write_unwind_dest(
    module: &Module,
    function: &Function,
    unwind_dest: Option<BlockId>,
    out: &mut String,
) {
    out.push_str(" unwind ");
    match unwind_dest {
        Some(dest) => {
            out.push_str("label %");
            let label = function
                .blocks
                .get(dest)
                .name
                .map(|name| module.name(name))
                .unwrap_or("0");
            let _ = write_name(out, label);
        }
        None => out.push_str("to caller"),
    }
}

fn write_pad_args(module: &Module, function: &Function, args: &[Operand], out: &mut String) {
    out.push_str(" [");
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_operand(module, function, *arg, out);
    }
    out.push(']');
}

fn write_operand(module: &Module, function: &Function, operand: Operand, out: &mut String) {
    write_type(out, &module.types, operand.ty);
    out.push(' ');
    write_value(module, function, operand, out);
}

fn write_value(module: &Module, function: &Function, operand: Operand, out: &mut String) {
    match operand.kind {
        OperandKind::Local(id) => {
            let name = function
                .local_name(id)
                .map(|name| module.name(name))
                .unwrap_or("0");
            out.push('%');
            let _ = write_name(out, name);
        }
        OperandKind::Const(id) => write_constant(module, id, out),
        OperandKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, id);
        }
        OperandKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, id);
        }
    }
}

fn write_constant(module: &Module, id: ConstId, out: &mut String) {
    let constant: &Constant = module.constant(id);
    match &constant.kind {
        ConstKind::Int(value) => {
            let bits = module.types.get(constant.ty).int_bits().unwrap_or(32);
            if bits == 1 {
                out.push_str(if *value & 1 == 1 { "true" } else { "false" });
            } else {
                let masked = if bits >= 128 {
                    *value
                } else {
                    *value & ((1u128 << bits) - 1)
                };
                let signed = if bits >= 128 {
                    masked as i128
                } else {
                    let shift = 128 - bits;
                    ((masked << shift) as i128) >> shift
                };
                write_i128(out, signed);
            }
        }
        ConstKind::Float(bits) => write_float(module, constant.ty, *bits, out),
        ConstKind::Null => out.push_str("null"),
        ConstKind::Undef => out.push_str("undef"),
        ConstKind::Poison => out.push_str("poison"),
        ConstKind::ZeroInitializer => out.push_str("zeroinitializer"),
        ConstKind::String(bytes) => {
            out.push('c');
            write_quoted_bytes(out, bytes);
        }
        ConstKind::MetadataString(text) => {
            out.push('!');
            write_quoted_bytes(out, text.as_bytes());
        }
        ConstKind::Expr(expr) => write_const_expr(module, constant.ty, expr, out),
        ConstKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, *id);
        }
        ConstKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, *id);
        }
        ConstKind::BlockAddress { function, block } => {
            out.push_str("blockaddress(@");
            write_function_name(out, module, *function);
            out.push_str(", %");
            let _ = write_name(out, module.name(*block));
            out.push(')');
        }
        ConstKind::InlineAsm {
            asm,
            constraints,
            sideeffect,
            alignstack,
            inteldialect,
            unwind,
            ..
        } => {
            out.push_str("asm");
            if *sideeffect {
                out.push_str(" sideeffect");
            }
            if *alignstack {
                out.push_str(" alignstack");
            }
            if *inteldialect {
                out.push_str(" inteldialect");
            }
            if *unwind {
                out.push_str(" unwind");
            }
            out.push(' ');
            write_quoted_bytes(out, asm);
            out.push_str(", ");
            write_quoted_bytes(out, constraints);
        }
        ConstKind::Aggregate(elems) => {
            let (open, close, padded) = match module.types.get(constant.ty) {
                Type::Array { .. } => ("[", "]", false),
                Type::Vector { .. } => ("<", ">", false),
                Type::Struct { packed: true, .. } => ("<{", "}>", true),
                Type::Struct { .. } => ("{", "}", true),
                _ => ("[", "]", false),
            };
            out.push_str(open);
            if padded && !elems.is_empty() {
                out.push(' ');
            }
            for (index, elem) in elems.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                let elem_constant = module.constant(*elem);
                write_type(out, &module.types, elem_constant.ty);
                out.push(' ');
                write_constant(module, *elem, out);
            }
            if padded && !elems.is_empty() {
                out.push(' ');
            }
            out.push_str(close);
        }
    }
}

fn write_const_expr(module: &Module, result_ty: TypeId, expr: &ConstExpr, out: &mut String) {
    match expr {
        ConstExpr::Gep {
            inbounds,
            source_ty,
            ptr,
            indices,
        } => {
            out.push_str("getelementptr ");
            if *inbounds {
                out.push_str("inbounds ");
            }
            out.push('(');
            write_type(out, &module.types, *source_ty);
            out.push_str(", ");
            write_const_operand(module, *ptr, out);
            for index in indices {
                out.push_str(", ");
                write_type(out, &module.types, index.ty);
                out.push(' ');
                write_const_value(module, index.value, out);
            }
            out.push(')');
        }
        ConstExpr::Cast { op, value } => {
            out.push_str(op.as_str());
            out.push_str(" (");
            write_const_operand(module, *value, out);
            out.push_str(" to ");
            write_type(out, &module.types, result_ty);
            out.push(')');
        }
    }
}

fn write_const_operand(module: &Module, operand: Operand, out: &mut String) {
    write_type(out, &module.types, operand.ty);
    out.push(' ');
    write_const_value(module, operand, out);
}

fn write_const_value(module: &Module, operand: Operand, out: &mut String) {
    match operand.kind {
        OperandKind::Const(id) => write_constant(module, id, out),
        OperandKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, id);
        }
        OperandKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, id);
        }
        OperandKind::Local(_) => out.push_str("%<local>"),
    }
}

fn write_i128(out: &mut String, value: i128) {
    let negative = value < 0;
    let mut magnitude = value.unsigned_abs();
    let mut buffer = [0u8; 40];
    let mut cursor = buffer.len();
    loop {
        cursor -= 1;
        buffer[cursor] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if negative {
        cursor -= 1;
        buffer[cursor] = b'-';
    }
    out.push_str(core::str::from_utf8(&buffer[cursor..]).expect("decimal digits"));
}

fn write_float(module: &Module, ty: TypeId, bits: u64, out: &mut String) {
    let kind = match module.types.get(ty) {
        Type::Float(kind) => *kind,
        _ => FloatKind::Double,
    };
    match kind {
        FloatKind::Half => {
            let _ = write!(out, "0xH{:04X}", bits & 0xffff);
        }
        FloatKind::BFloat => {
            let _ = write!(out, "0xR{:04X}", bits & 0xffff);
        }
        FloatKind::Float => {
            let bits = bits as u32;
            if let Some(text) = decimal_float_text(f64::from(f32::from_bits(bits)), Some(bits)) {
                out.push_str(&text);
            } else {
                let _ = write!(out, "0x{:016X}", f32_bits_to_f64_bits(bits));
            }
        }
        FloatKind::Double => {
            if let Some(text) = decimal_float_text(f64::from_bits(bits), None) {
                out.push_str(&text);
            } else {
                let _ = write!(out, "0x{:X}", bits);
            }
        }
        FloatKind::X86Fp80 => {
            let _ = write!(out, "0xK{:020X}", bits);
        }
        FloatKind::Fp128 => {
            let _ = write!(out, "0xL{:032X}", bits);
        }
        FloatKind::PpcFp128 => {
            let _ = write!(out, "0xM{:032X}", bits);
        }
    }
}

fn decimal_float_text(value: f64, f32_bits: Option<u32>) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = format!("{value:.6e}");
    let parsed: f64 = text.parse().ok()?;
    let round_trips = match f32_bits {
        Some(bits) => (parsed as f32).to_bits() == bits,
        None => parsed.to_bits() == value.to_bits(),
    };
    if !round_trips {
        return None;
    }
    let (mantissa, exponent) = text.split_once('e')?;
    let (sign, digits) = match exponent.strip_prefix('-') {
        Some(digits) => ('-', digits),
        None => ('+', exponent.strip_prefix('+').unwrap_or(exponent)),
    };
    let digits = digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut out = String::with_capacity(text.len() + 1);
    out.push_str(mantissa);
    out.push('e');
    out.push(sign);
    if digits.len() < 2 {
        out.push('0');
    }
    out.push_str(digits);
    Some(out)
}

fn f32_bits_to_f64_bits(bits: u32) -> u64 {
    let sign = ((bits >> 31) as u64) << 63;
    let exp = ((bits >> 23) & 0xff) as u64;
    let frac = (bits & 0x007f_ffff) as u64;
    if exp == 0xff {
        if frac == 0 {
            return sign | 0x7ff0_0000_0000_0000;
        }
        let payload = (frac << 29).max(1);
        return sign | 0x7ff0_0000_0000_0000 | payload;
    }
    (f32::from_bits(bits) as f64).to_bits()
}

fn write_int_flags(flags: IntFlags, out: &mut String) {
    if flags.nsw {
        out.push_str(" nsw");
    }
    if flags.nuw {
        out.push_str(" nuw");
    }
    if flags.exact {
        out.push_str(" exact");
    }
}

fn write_fastmath(flags: FastMath, out: &mut String) {
    if flags.fast {
        out.push_str(" fast");
    }
    if flags.nnan {
        out.push_str(" nnan");
    }
    if flags.ninf {
        out.push_str(" ninf");
    }
    if flags.nsz {
        out.push_str(" nsz");
    }
    if flags.arcp {
        out.push_str(" arcp");
    }
    if flags.contract {
        out.push_str(" contract");
    }
    if flags.afn {
        out.push_str(" afn");
    }
    if flags.reassoc {
        out.push_str(" reassoc");
    }
}

fn is_calling_convention(attr: &Attribute) -> bool {
    attr.0.starts_with("cc ")
        || matches!(
            attr.0.as_str(),
            "fastcc" | "coldcc" | "swiftcc" | "tailcc" | "preserve_mostcc" | "preserve_allcc"
        )
}
