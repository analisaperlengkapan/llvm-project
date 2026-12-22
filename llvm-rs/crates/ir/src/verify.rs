//! Structural verifier for the first Track B IR slice.

use std::collections::HashSet;

use llvm_rust_support::{Error, FastHashMap, FastHashSet, Symbol};

use crate::attrs::{is_absent_vscale_range, parse_u32_pair};
use crate::constant::{ConstExpr, ConstKind};
use crate::debug::{DebugKind, DebugNode};
use crate::function::{BlockId, FuncId, Function, LocalId};
use crate::inline_asm::{ConstraintKind, parse_constraints};
use crate::inst::{
    AtomicOrdering, AtomicRmwOp, Attribute, CallData, CastOp, CmpXchgData, GepIndex,
    InsertValueData, InstId, InstKind, Instruction, LandingPadClause,
};
use crate::linkage::{Linkage, Visibility};
use crate::module::{Global, GlobalId, GlobalKind, Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::{Type, TypeId, TypeTable};
use crate::value::{Operand, OperandKind};

/// Verification error type.
pub type VerifyError = Error;

/// Verifies module structure. Returns every error found.
pub fn verify_module(module: &Module) -> Result<(), Vec<VerifyError>> {
    let mut errors = verify_module_globals(module);
    let mut checked = AttrCheckCache::default();
    for (id, function) in module.functions.iter() {
        verify_function_entry(module, id, function, &mut checked, &mut errors);
    }
    verify_module_tail(module, errors)
}

/// Verifies every module-level table except function bodies.
pub fn verify_module_globals(module: &Module) -> Vec<VerifyError> {
    let mut errors = Vec::new();

    let reaches_cycle = types_reaching_a_cycle(&module.types);
    for (id, ty) in module.types.iter() {
        if let Type::Struct {
            name: Some(name), ..
        } = ty
        {
            if !module.types.is_defined(id) {
                errors.push(Error::verify(format!(
                    "type %{name} is referenced but never defined"
                )));
            } else if reaches_cycle[id as usize] {
                errors.push(Error::verify(format!(
                    "identified structure type '{name}' is recursive"
                )));
            }
        }
    }

    for (_, constant) in module.constants.iter() {
        match &constant.kind {
            ConstKind::Expr(expr) => verify_const_expr(module, constant.ty, expr, &mut errors),
            ConstKind::BlockAddress { function, block } => {
                verify_block_address(module, constant.ty, *function, *block, &mut errors);
            }
            ConstKind::InlineAsm(data) => {
                if !matches!(module.types.get(constant.ty), Type::Pointer(_)) {
                    errors.push(Error::verify("inline asm type is not a pointer"));
                }
                if !module.types.is_valid(data.fn_ty)
                    || !matches!(module.types.get(data.fn_ty), Type::Function { .. })
                {
                    errors.push(Error::verify("inline asm type is not a function type"));
                }
            }
            _ => {}
        }
    }

    for (_, global) in module.globals.iter() {
        if !module.types.is_valid(global.ty) {
            if module.function_named(global.name).is_some() {
                continue;
            }
            errors.push(Error::verify(format!(
                "global @{} is referenced but never defined",
                module.name(global.name)
            )));
            continue;
        }
        if global.kind == GlobalKind::Variable
            && (!is_first_class_type(module, global.ty)
                || (global.init.is_some() && !module.is_sized_type(global.ty)))
        {
            errors.push(Error::verify(format!(
                "invalid type for global variable @{}",
                module.name(global.name)
            )));
            continue;
        }
        verify_symbol_visibility(
            module,
            if global.kind.is_alias() {
                "alias"
            } else {
                "global"
            },
            global.name,
            global.linkage,
            global.visibility,
            &mut errors,
        );
        if let Some(comdat) = global.comdat
            && module.comdat_named(comdat).is_none()
        {
            errors.push(Error::verify(format!(
                "global @{} uses undefined comdat `${}`",
                module.name(global.name),
                module.name(comdat)
            )));
        }
        if global.kind.is_alias() {
            if global.comdat.is_some() {
                errors.push(Error::verify(format!(
                    "alias @{} may not be in a comdat",
                    module.name(global.name)
                )));
            }
            let valid_linkage = if global.kind == GlobalKind::IFunc {
                matches!(
                    global.linkage,
                    Linkage::External
                        | Linkage::Private
                        | Linkage::Internal
                        | Linkage::LinkOnce
                        | Linkage::Weak
                        | Linkage::LinkOnceOdr
                        | Linkage::WeakOdr
                )
            } else {
                matches!(
                    global.linkage,
                    Linkage::External
                        | Linkage::Private
                        | Linkage::Internal
                        | Linkage::LinkOnce
                        | Linkage::Weak
                        | Linkage::LinkOnceOdr
                        | Linkage::WeakOdr
                        | Linkage::AvailableExternally
                )
            };
            if !valid_linkage {
                errors.push(Error::verify(format!(
                    "{} @{} has invalid linkage",
                    if global.kind == GlobalKind::IFunc {
                        "ifunc"
                    } else {
                        "alias"
                    },
                    module.name(global.name)
                )));
            }
            match global.init {
                Some(init) => {
                    if !matches!(module.types.get(module.constant(init).ty), Type::Pointer(_)) {
                        errors.push(Error::verify(format!(
                            "alias @{} target is not a pointer",
                            module.name(global.name)
                        )));
                    } else if global.kind == GlobalKind::IFunc {
                        verify_ifunc_resolver(module, global, init, &mut errors);
                    } else {
                        verify_alias(module, global, init, &mut errors);
                    }
                }
                None => errors.push(Error::verify(format!(
                    "alias @{} has no target",
                    module.name(global.name)
                ))),
            }
            continue;
        }
        match global.init {
            Some(init) => {
                let constant = module.constant(init);
                if constant.ty != global.ty {
                    errors.push(Error::verify(format!(
                        "initializer type for @{} does not match the global type",
                        module.name(global.name)
                    )));
                }
            }
            None => {
                if !matches!(global.linkage, Linkage::External | Linkage::ExternWeak) {
                    errors.push(Error::verify(format!(
                        "global @{} has non-external linkage but no initializer",
                        module.name(global.name)
                    )));
                }
                if global.comdat.is_some() {
                    errors.push(Error::verify(format!(
                        "declaration @{} may not be in a comdat",
                        module.name(global.name)
                    )));
                }
            }
        }
        if global.linkage == Linkage::Common && global.comdat.is_some() {
            errors.push(Error::verify(format!(
                "'common' global @{} may not be in a comdat",
                module.name(global.name)
            )));
        }
    }

    errors
}

/// Verifies one function and its body. Errors stay in the function's source order.
pub fn verify_function_errors(module: &Module, id: FuncId) -> Vec<VerifyError> {
    verify_functions_errors(module, &[id])
        .pop()
        .expect("one function")
}

/// Verifies a group of functions, sharing attribute-group checks across them.
pub fn verify_functions_errors(module: &Module, ids: &[FuncId]) -> Vec<Vec<VerifyError>> {
    let mut checked = AttrCheckCache::default();
    ids.iter()
        .map(|&id| {
            let mut errors = Vec::new();
            if let Some(function) = module.functions.try_get(id) {
                verify_function_entry(module, id, function, &mut checked, &mut errors);
            }
            errors
        })
        .collect()
}

fn verify_function_entry(
    module: &Module,
    id: FuncId,
    function: &Function,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if function.is_placeholder && module.name(function.name).starts_with(".remangle.") {
        return;
    }
    if !module.types.is_valid(function.ty) {
        if module.global_named(function.name).is_some()
            || module.name(function.name).starts_with("llvm.")
        {
            return;
        }
        errors.push(Error::verify(format!(
            "function @{} is referenced but never defined",
            module.name(function.name)
        )));
        return;
    }
    let Some((ret, params, _)) = module.function_type(id) else {
        errors.push(Error::verify(format!(
            "function @{} does not have a function type",
            module.name(function.name)
        )));
        return;
    };
    verify_symbol_visibility(
        module,
        "function",
        function.name,
        function.linkage,
        function.visibility,
        errors,
    );
    if params.len() != function.param_count() {
        errors.push(Error::verify(format!(
            "function @{} parameter count does not match its type",
            module.name(function.name)
        )));
    } else {
        for (index, expected) in params.iter().enumerate() {
            if function.local_type(index as u32) != *expected {
                errors.push(Error::verify(format!(
                    "parameter {index} of @{} does not match the function type",
                    module.name(function.name)
                )));
            }
            if matches!(module.types.get(*expected), Type::Void | Type::Label) {
                errors.push(Error::verify(format!(
                    "invalid type for function argument in @{}",
                    module.name(function.name)
                )));
            }
        }
    }
    if let Some(comdat) = function.comdat()
        && module.comdat_named(comdat).is_none()
    {
        errors.push(Error::verify(format!(
            "function @{} uses undefined comdat `${}`",
            module.name(function.name),
            module.name(comdat)
        )));
    }
    verify_function_attributes(module, function, ret, &params, checked, errors);
    verify_intrinsic_signature(module, function, ret, &params, errors);
    if function.is_declaration {
        if function.comdat().is_some() {
            errors.push(Error::verify(format!(
                "declaration @{} may not be in a comdat",
                module.name(function.name)
            )));
        }
        return;
    }
    if function.entry().is_none() {
        errors.push(Error::verify(format!(
            "function @{} has a body but no entry block",
            module.name(function.name)
        )));
    }
    verify_function(module, id, function, ret, checked, errors);
}

pub fn verify_module_tail(
    module: &Module,
    mut errors: Vec<VerifyError>,
) -> Result<(), Vec<VerifyError>> {
    verify_intrinsic_users(module, &mut errors);
    verify_metadata(module, &mut errors);
    crate::verify_debug::verify_debug_info(module, &mut errors);
    render_dumps(module, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// A value C++'s Verifier prints after a message (`VerifierSupport::Write`).
/// An error carries it as a note until `render_dumps` replaces the note with
/// the value's text: printing needs the whole module's slot numbering, so
/// every value of every error is printed in one pass at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Dump {
    /// An instruction, and a call argument printed before it (an index).
    Inst(FuncId, InstId, Option<u32>),
    /// A metadata node, string or value: `!N = ...`, `!"..."`, `i32 0`.
    Metadata(MetadataId),
    /// One of an instruction's debug records: `#dbg_value(...)`.
    Record(FuncId, InstId, u32),
    /// A basic block as an operand: `label %entry`.
    Block(FuncId, BlockId),
    /// A function as an operand: `ptr @f`.
    Function(FuncId),
    /// A global as an operand: `ptr @g`.
    Global(GlobalId),
    /// A named metadata node: `!name = !{...}` and an empty line.
    NamedMetadata(u32),
    /// An unsigned number, such as a line.
    Number(u64),
}

/// The first character of a note that `render_dumps` replaces.
const DUMP_MARK: char = '\u{1}';

/// A note on an error that C++ reports with no value after it
/// (`CheckFailed(message)`): no instruction is printed for it.
const NO_DUMP: &str = "\u{2}";

/// A note on an error that C++ reports with a call argument and then the
/// call (`Check(..., ArgVal, &Call)`): the mark, then the argument's index.
const ARG_MARK: char = '\u{3}';

impl Dump {
    fn note(self) -> String {
        match self {
            Dump::Inst(func, inst, Some(arg)) => {
                format!("{DUMP_MARK}I {} {} {arg}", func.raw(), inst.raw())
            }
            Dump::Inst(func, inst, None) => format!("{DUMP_MARK}I {} {}", func.raw(), inst.raw()),
            Dump::Metadata(id) => format!("{DUMP_MARK}M {}", id.raw()),
            Dump::Record(func, inst, index) => {
                format!("{DUMP_MARK}R {} {} {index}", func.raw(), inst.raw())
            }
            Dump::Block(func, block) => format!("{DUMP_MARK}B {} {}", func.raw(), block.raw()),
            Dump::Function(func) => format!("{DUMP_MARK}F {}", func.raw()),
            Dump::Global(global) => format!("{DUMP_MARK}G {}", global.raw()),
            Dump::NamedMetadata(index) => format!("{DUMP_MARK}N {index}"),
            Dump::Number(value) => format!("{DUMP_MARK}U {value}"),
        }
    }

    fn parse(note: &str) -> Option<Self> {
        let rest = note.strip_prefix(DUMP_MARK)?;
        let mut fields = rest.split(' ');
        let tag = fields.next()?;
        let mut number = || -> Option<u32> { fields.next()?.parse().ok() };
        Some(match tag {
            "I" => {
                let func = FuncId::from_raw(number()?);
                let inst = InstId::from_raw(number()?);
                Dump::Inst(func, inst, number())
            }
            "M" => Dump::Metadata(MetadataId::from_raw(number()?)),
            "R" => Dump::Record(
                FuncId::from_raw(number()?),
                InstId::from_raw(number()?),
                number()?,
            ),
            "B" => Dump::Block(FuncId::from_raw(number()?), BlockId::from_raw(number()?)),
            "F" => Dump::Function(FuncId::from_raw(number()?)),
            "G" => Dump::Global(GlobalId::from_raw(number()?)),
            "N" => Dump::NamedMetadata(number()?),
            "U" => Dump::Number(fields.next()?.parse().ok()?),
            _ => return None,
        })
    }
}

/// Appends values to print after an error's message, in order.
pub(crate) fn push_dumps(error: &mut VerifyError, dumps: &[Dump]) {
    error.notes.extend(dumps.iter().map(|dump| dump.note()));
}

/// A note on an error about the module's own structure, such as an index out
/// of range: printing the module is not safe.
const MALFORMED: &str = "\u{4}";

/// The most errors one call reports. C++ stops at the first failed `Check`
/// of a visitor, but the checks of a call's attributes are functions of
/// their own, and several can fail.
const MAX_CALL_ERRORS: usize = 8;

/// Keeps the errors of one instruction, `errors[before..]`, that C++ would
/// report: the first, and for a call the first with each message. The text
/// of the instruction follows each of them, so without a bound an
/// instruction with n failures would print n times its own size.
fn limit_instruction_errors(errors: &mut Vec<VerifyError>, before: usize, kind: &InstKind) {
    if errors.len() - before < 2 {
        return;
    }
    if !matches!(
        kind,
        InstKind::Call { .. } | InstKind::Invoke { .. } | InstKind::CallBr { .. }
    ) {
        errors.truncate(before + 1);
        return;
    }
    let mut kept = before;
    for at in before..errors.len() {
        if errors[before..kept]
            .iter()
            .all(|error| error.message != errors[at].message)
        {
            errors.swap(kept, at);
            kept += 1;
            if kept - before == MAX_CALL_ERRORS {
                break;
            }
        }
    }
    errors.truncate(kept);
}

fn malformed(message: impl Into<String>) -> VerifyError {
    let mut error = Error::verify(message);
    error.notes.push(MALFORMED.to_string());
    error
}

fn without_dump(mut error: VerifyError) -> VerifyError {
    error.notes.push(NO_DUMP.to_string());
    error
}

fn with_arg_dump(mut error: VerifyError, index: usize) -> VerifyError {
    error.notes.push(format!("{ARG_MARK}{index}"));
    error
}

/// The instruction that defines argument `index` of the call `inst_id`.
fn argument_definition(function: &Function, inst_id: InstId, index: usize) -> Option<InstId> {
    let (InstKind::Call { data, .. }
    | InstKind::Invoke { data, .. }
    | InstKind::CallBr { data, .. }) = &function.insts[inst_id].kind
    else {
        return None;
    };
    match data.args.get(index)?.kind() {
        OperandKind::Local(local) if (local as usize) < function.locals.len() => {
            function.local(local).def()
        }
        _ => None,
    }
}

fn mark_instruction_dump(
    error: &mut VerifyError,
    func_id: FuncId,
    function: &Function,
    inst_id: InstId,
) {
    if error
        .notes
        .iter()
        .any(|note| note == NO_DUMP || note.starts_with(DUMP_MARK))
    {
        return;
    }
    let arg = error
        .notes
        .iter()
        .position(|note| note.starts_with(ARG_MARK))
        .and_then(|at| error.notes.remove(at)[ARG_MARK.len_utf8()..].parse().ok());
    // VerifierSupport::Write prints an instruction in full, and any other
    // value as an operand.
    let definition =
        arg.and_then(|index: u32| argument_definition(function, inst_id, index as usize));
    if let Some(definition) = definition {
        push_dumps(error, &[Dump::Inst(func_id, definition, None)]);
    }
    let arg = arg.filter(|_| definition.is_none());
    push_dumps(error, &[Dump::Inst(func_id, inst_id, arg)]);
}

/// Replaces every dump note with the value's text, printed once for all of
/// them, and drops the other marks. A `malformed` module is not safe to
/// print, and gets no dump.
fn render_dumps(module: &Module, errors: &mut [VerifyError]) {
    if errors.iter().all(|error| error.notes.is_empty()) {
        return;
    }
    let malformed = errors
        .iter()
        .any(|error| error.notes.iter().any(|note| note == MALFORMED));
    let mut wanted = crate::print::DumpRequest::default();
    for error in errors.iter() {
        for note in &error.notes {
            if let Some(dump) = Dump::parse(note) {
                wanted.add(dump);
            }
        }
    }
    let texts = if malformed || wanted.is_empty() {
        crate::print::DumpTexts::default()
    } else {
        crate::print::dump_texts(module, wanted)
    };
    for error in errors {
        if error.notes.is_empty() {
            continue;
        }
        let notes = std::mem::take(&mut error.notes);
        for note in notes {
            let Some(dump) = Dump::parse(&note) else {
                if note != NO_DUMP && note != MALFORMED && !note.starts_with(ARG_MARK) {
                    error.notes.push(note);
                }
                continue;
            };
            texts.push_text(dump, &mut error.notes);
        }
    }
}

/// An intrinsic may only be the callee of a call with its own function type,
/// as `Function::hasAddressTaken` sees it in the C++ verifier. Any other use
/// (a global initializer, a constant, an argument, a stored value) takes its
/// address.
fn verify_intrinsic_users(module: &Module, errors: &mut Vec<VerifyError>) {
    let intrinsics: FastHashSet<FuncId> = module
        .functions
        .iter()
        .filter(|(_, function)| {
            !function.is_placeholder && module.name(function.name).starts_with("llvm.")
        })
        .map(|(id, _)| id)
        .collect();
    if intrinsics.is_empty() {
        return;
    }
    let mut taken: FastHashSet<FuncId> = FastHashSet::default();
    let mut visited: FastHashSet<crate::constant::ConstId> = FastHashSet::default();
    let mut visit = |operand: &Operand, taken: &mut FastHashSet<FuncId>| {
        let mut stack = Vec::new();
        match operand.kind() {
            OperandKind::Function(id) => {
                if intrinsics.contains(&id) {
                    taken.insert(id);
                }
            }
            OperandKind::Const(id) => stack.push(id),
            _ => {}
        }
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            match &module.constant(id).kind {
                ConstKind::Function(function) => {
                    if intrinsics.contains(function) {
                        taken.insert(*function);
                    }
                }
                ConstKind::Aggregate(elements) => stack.extend(elements.iter().copied()),
                ConstKind::Expr(expr) => {
                    crate::module::for_each_const_expr_operand(expr, |value| match value.kind() {
                        OperandKind::Function(function) => {
                            if intrinsics.contains(&function) {
                                taken.insert(function);
                            }
                        }
                        OperandKind::Const(child) => stack.push(child),
                        _ => {}
                    });
                }
                _ => {}
            }
        }
    };
    let callee_of = |operand: &Operand| match operand.kind() {
        OperandKind::Function(id) => Some(id),
        OperandKind::Const(id) => match module.constant(id).kind {
            ConstKind::Function(id) => Some(id),
            _ => None,
        },
        _ => None,
    };
    for (_, global) in module.globals.iter() {
        if let Some(init) = global.init {
            visit(
                &Operand::constant(module.constant(init).ty, init),
                &mut taken,
            );
        }
    }
    for (_, function) in module.functions.iter() {
        if function.is_placeholder {
            continue;
        }
        if let Some(personality) = function.personality() {
            visit(&personality, &mut taken);
        }
        if let Some(prefix) = function.prefix() {
            visit(&prefix, &mut taken);
        }
        if let Some(prologue) = function.prologue() {
            visit(&prologue, &mut taken);
        }
        for (_, block) in function.blocks_in_order() {
            for &inst in &block.insts {
                let kind = &function.insts[inst].kind;
                let data = match kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => data,
                    _ => {
                        crate::module::for_each_operand(kind, |operand| visit(operand, &mut taken));
                        continue;
                    }
                };
                match callee_of(&data.callee) {
                    Some(id)
                        if intrinsics.contains(&id) && module.functions[id].ty == data.fn_ty => {}
                    _ => visit(&data.callee, &mut taken),
                }
                for arg in &data.args {
                    visit(arg, &mut taken);
                }
                for bundle in &data.operand_bundles {
                    if bundle.tag == "clang.arc.attachedcall" {
                        continue;
                    }
                    for input in &bundle.inputs {
                        visit(input, &mut taken);
                    }
                }
            }
        }
    }
    for (id, _) in module.functions.iter() {
        if taken.contains(&id) {
            errors.push(Error::verify("Invalid user of intrinsic instruction!"));
        }
    }
}

fn verify_metadata(module: &Module, errors: &mut Vec<VerifyError>) {
    for (id, metadata) in module.metadata.iter() {
        match metadata {
            Metadata::Placeholder => {
                errors.push(malformed(format!(
                    "metadata !{id:?} has an unresolved definition"
                )));
            }
            Metadata::Value { ty, value } => {
                if !module.types.is_valid(*ty) {
                    errors.push(Error::verify("metadata value type is invalid"));
                } else if module.constant(*value).ty != *ty {
                    errors.push(Error::verify(
                        "metadata value type does not match its constant",
                    ));
                }
            }
            Metadata::LocalValue {
                function,
                ty,
                local,
            } => {
                if !module.types.is_valid(*ty) {
                    errors.push(Error::verify("metadata local value type is invalid"));
                } else if let Some(function) = module.functions.try_get(*function) {
                    if (*local as usize) >= function.locals.len() {
                        errors.push(malformed(
                            "metadata local value references an unknown local",
                        ));
                    } else if function.local_type(*local) != *ty {
                        errors.push(Error::verify(
                            "metadata local value type does not match its local",
                        ));
                    }
                } else {
                    errors.push(malformed(
                        "metadata local value references an unknown function",
                    ));
                }
            }
            Metadata::Node { operands, .. } => {
                for operand in operands {
                    let referenced = match operand {
                        MetadataOperand::Null => continue,
                        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => *id,
                    };
                    match module.metadata.try_get(referenced) {
                        Some(Metadata::Placeholder) => errors.push(malformed(
                            "metadata node references an unresolved definition",
                        )),
                        Some(_) => {}
                        None => errors.push(malformed("metadata node references an unknown entry")),
                    }
                }
            }
            Metadata::Debug(_) | Metadata::Location { .. } => {
                let mut refs = Vec::new();
                match metadata {
                    Metadata::Debug(node) => {
                        verify_debug_node(module, node, errors);
                        node.push_metadata_refs(&mut refs);
                    }
                    Metadata::Location { location, .. } => {
                        if location.scope.is_none() {
                            errors.push(Error::verify(
                                "missing required field 'scope' on !DILocation",
                            ));
                        }
                        location.push_metadata_refs(&mut refs);
                    }
                    _ => unreachable!("matched a debug entry"),
                }
                for referenced in refs {
                    match module.metadata.try_get(referenced) {
                        Some(Metadata::Placeholder) => errors.push(malformed(
                            "debug metadata references an unresolved definition",
                        )),
                        Some(_) => {}
                        None => {
                            errors.push(malformed("debug metadata references an unknown entry"))
                        }
                    }
                }
            }
            Metadata::String(_) => {}
        }
    }
    for (name, nodes) in &module.named_metadata {
        for id in nodes {
            match module.metadata.try_get(*id) {
                Some(Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }) => {}
                _ => errors.push(Error::verify(format!(
                    "named metadata `!{}` references a non-node entry",
                    module.name(*name)
                ))),
            }
        }
    }
    // Instructions share scope lists, and C++ verifies a list again for each
    // of them. Verify each once and repeat its errors for every user, so the
    // cost does not grow with the product of the two.
    let mut scope_lists = ScopeListErrors::default();
    for (_, function) in module.functions.iter() {
        verify_attachments(module, function.metadata().iter().map(|a| a.node), errors);
        if !function.is_declaration {
            for kind in ["prof", "kcfi_type"] {
                let count = function
                    .metadata()
                    .iter()
                    .filter(|attachment| attachment.kind == kind)
                    .count();
                if count > 1 {
                    errors.push(Error::verify(format!(
                        "function must have a single !{kind} attachment"
                    )));
                }
            }
        }
        // Verifier::verifyNoAliasScopeDecl checks the declarations' lists
        // after the function's instructions.
        let mut scope_declarations = Vec::new();
        for (inst_id, instruction) in function.insts.iter() {
            let inst_metadata = function.inst_metadata.get(inst_id);
            // visitCallBase returns before visitInstruction and
            // visitIntrinsicCall when the call's signature check fails: its
            // attachments are not checked, and an intrinsic call is not
            // collected. Debug records are, as C++ visits them first.
            let call_failed = match &instruction.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => {
                    let result_ty = function.inst_result(inst_id).and_then(|local| {
                        function
                            .locals
                            .get(local as usize)
                            .map(|_| function.local_type(local))
                    });
                    call_signature_error(module, data, result_ty).is_some()
                }
                _ => false,
            };
            if !call_failed {
                verify_attachments(module, inst_metadata.nodes(), errors);
                for attachment in inst_metadata.metadata {
                    if matches!(attachment.kind.as_str(), "alias.scope" | "noalias") {
                        scope_lists.verify(module, attachment.node, false, errors);
                    }
                }
                if let InstKind::Call { data, .. } = &instruction.kind
                    && let OperandKind::Function(callee) = data.callee.kind()
                    && module.name(module.functions[callee].name)
                        == "llvm.experimental.noalias.scope.decl"
                {
                    scope_declarations.push(data.args.first().map(|arg| arg.kind()));
                }
            }
            for record in inst_metadata.debug_records {
                let mut refs = Vec::new();
                record.push_metadata_refs(&mut refs);
                for id in refs {
                    match module.metadata.try_get(id) {
                        Some(Metadata::Placeholder) => errors.push(malformed(
                            "debug record references an unresolved definition",
                        )),
                        Some(_) => {}
                        None => errors.push(malformed(
                            "debug record references an unknown metadata entry",
                        )),
                    }
                }
            }
        }
        // verifyNoAliasScopeDecl: a declaration's own checks end the whole
        // walk; errors in a list's scopes are reported and the walk goes on.
        for argument in scope_declarations {
            let Some(OperandKind::Metadata(id)) = argument else {
                errors.push(Error::verify(
                    "llvm.experimental.noalias.scope.decl must have a MetadataAsValue argument",
                ));
                break;
            };
            if !matches!(
                module.metadata(id),
                Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
            ) {
                errors.push(Error::verify("!id.scope.list must point to an MDNode"));
                break;
            }
            if metadata_operand_prefix(module, id).map(|(count, _)| count) != Some(1) {
                errors.push(Error::verify(
                    "!id.scope.list must point to a list with a single scope",
                ));
                break;
            }
            scope_lists.verify(module, id, true, errors);
        }
    }
    for (_, global) in module.globals.iter() {
        verify_attachments(module, global.metadata().iter().map(|a| a.node), errors);
    }
}

fn metadata_operand_node(module: &Module, operand: &MetadataOperand) -> Option<MetadataId> {
    match operand {
        MetadataOperand::Node(id) => Some(*id),
        MetadataOperand::Inline(id)
            if matches!(
                module.metadata(*id),
                Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
            ) =>
        {
            Some(*id)
        }
        _ => None,
    }
}

/// `mdconst::dyn_extract_or_null<ConstantInt>` with a bit width of 1.
fn metadata_operand_is_bool(module: &Module, operand: &MetadataOperand) -> bool {
    let (MetadataOperand::Inline(id) | MetadataOperand::Node(id)) = operand else {
        return false;
    };
    let Metadata::Value { ty, value } = module.metadata(*id) else {
        return false;
    };
    matches!(module.types.get(*ty), Type::Int(1))
        && matches!(module.constant(*value).kind, ConstKind::Int(_))
}

fn metadata_operand_string(module: &Module, operand: &MetadataOperand) -> bool {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => {
            matches!(module.metadata(*id), Metadata::String(_))
        }
        MetadataOperand::Null => false,
    }
}

/// Returns metadata operands in LLVM order for tuple and specialized nodes.
fn metadata_operands(module: &Module, id: MetadataId) -> Option<Vec<MetadataOperand>> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => Some(operands.clone()),
        Metadata::Debug(node) => match &node.kind {
            crate::debug::DebugKind::Expression { .. } => Some(Vec::new()),
            crate::debug::DebugKind::Generic {
                header, operands, ..
            } => {
                let mut view = Vec::with_capacity(1 + operands.len());
                view.push(match *header {
                    Some(id) if matches!(module.metadata(id), Metadata::String(_)) => {
                        MetadataOperand::Inline(id)
                    }
                    Some(_) => return None,
                    None => MetadataOperand::Null,
                });
                view.extend(
                    operands
                        .iter()
                        .map(|&operand| generic_node_operand(module, operand)),
                );
                Some(view)
            }
            _ => None,
        },
        _ => None,
    }
}

/// A `GenericDINode` operand as `metadata_operands` lists it.
fn generic_node_operand(module: &Module, id: MetadataId) -> MetadataOperand {
    if matches!(
        module.metadata(id),
        Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
    ) {
        MetadataOperand::Node(id)
    } else {
        MetadataOperand::Inline(id)
    }
}

/// How many operands `metadata_operands` would list for `id`, and the first
/// three of them (`Null` past the end). A scope or domain check reads no
/// more, so a wide node costs it nothing.
fn metadata_operand_prefix(
    module: &Module,
    id: MetadataId,
) -> Option<(usize, [MetadataOperand; 3])> {
    let mut prefix = [
        MetadataOperand::Null,
        MetadataOperand::Null,
        MetadataOperand::Null,
    ];
    match module.metadata(id) {
        Metadata::Node { operands, .. } => {
            for (slot, operand) in prefix.iter_mut().zip(operands) {
                *slot = operand.clone();
            }
            Some((operands.len(), prefix))
        }
        Metadata::Debug(node) => match &node.kind {
            crate::debug::DebugKind::Expression { .. } => Some((0, prefix)),
            crate::debug::DebugKind::Generic {
                header, operands, ..
            } => {
                prefix[0] = match *header {
                    Some(id) if matches!(module.metadata(id), Metadata::String(_)) => {
                        MetadataOperand::Inline(id)
                    }
                    Some(_) => return None,
                    None => MetadataOperand::Null,
                };
                for (slot, &operand) in prefix[1..].iter_mut().zip(operands) {
                    *slot = generic_node_operand(module, operand);
                }
                Some((1 + operands.len(), prefix))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The errors of each scope list verified so far, by list and by whether it
/// must hold a single scope.
#[derive(Default)]
struct ScopeListErrors(FastHashMap<(MetadataId, bool), Vec<VerifyError>>);

impl ScopeListErrors {
    fn verify(
        &mut self,
        module: &Module,
        id: MetadataId,
        single_scope: bool,
        errors: &mut Vec<VerifyError>,
    ) {
        let found = self.0.entry((id, single_scope)).or_insert_with(|| {
            let mut found = Vec::new();
            verify_alias_scope_list(module, id, single_scope, &mut found);
            found
        });
        errors.extend(found.iter().cloned());
    }
}

fn verify_alias_scope_list(
    module: &Module,
    id: MetadataId,
    single_scope: bool,
    errors: &mut Vec<VerifyError>,
) {
    let Some(operands) = metadata_operands(module, id) else {
        errors.push(Error::verify("scope list must be a metadata node"));
        return;
    };
    if single_scope && operands.len() != 1 {
        errors.push(Error::verify(
            "!id.scope.list must point to a list with a single scope",
        ));
        return;
    }
    for operand in &operands {
        let Some(scope) = metadata_operand_node(module, operand) else {
            errors.push(Error::verify("scope list must consist of MDNodes"));
            return;
        };
        if let Some(message) = alias_scope_error(module, scope) {
            errors.push(Error::verify(message));
        }
    }
}

/// Verifier::visitAliasScopeMetadata: each check ends the scope's
/// verification, so a scope reports at most its first error.
fn alias_scope_error(module: &Module, id: MetadataId) -> Option<&'static str> {
    let Some((count, operands)) = metadata_operand_prefix(module, id) else {
        return Some("scope must have two or three operands");
    };
    if !(2..=3).contains(&count) {
        return Some("scope must have two or three operands");
    }
    let first_ok = matches!(
        &operands[0],
        MetadataOperand::Node(operand) | MetadataOperand::Inline(operand) if *operand == id
    ) || metadata_operand_string(module, &operands[0]);
    if !first_ok {
        return Some("first scope operand must be self-referential or string");
    }
    if count == 3 && !metadata_operand_string(module, &operands[2]) {
        return Some("third scope operand must be string (if used)");
    }
    let Some(domain) = metadata_operand_node(module, &operands[1]) else {
        return Some("second scope operand must be MDNode");
    };
    let Some((domain_count, domain_operands)) = metadata_operand_prefix(module, domain) else {
        return Some("domain must have two or three operands");
    };
    if !(2..=3).contains(&domain_count) {
        return Some("domain must have two or three operands");
    }
    let first_ok = matches!(
        &domain_operands[0],
        MetadataOperand::Node(operand) | MetadataOperand::Inline(operand) if *operand == domain
    ) || metadata_operand_string(module, &domain_operands[0]);
    if !first_ok {
        return Some("first domain operand must be self-referential or string");
    }
    if !metadata_operand_is_bool(module, &domain_operands[1]) {
        return Some("second domain operand must be an i1 constant");
    }
    if domain_count == 3 && !metadata_operand_string(module, &domain_operands[2]) {
        return Some("third domain operand must be string (if used)");
    }
    None
}

fn verify_symbol_visibility(
    module: &Module,
    kind: &str,
    name: Symbol,
    linkage: Linkage,
    visibility: Visibility,
    errors: &mut Vec<VerifyError>,
) {
    if matches!(linkage, Linkage::Private | Linkage::Internal) && visibility != Visibility::Default
    {
        errors.push(Error::verify(format!(
            "{kind} @{} with local linkage must have default visibility",
            module.name(name)
        )));
    }
}

fn verify_debug_node(module: &Module, node: &DebugNode, errors: &mut Vec<VerifyError>) {
    match &node.kind {
        DebugKind::CompileUnit {
            language,
            file,
            emission_kind,
            ..
        } => {
            if !node.distinct {
                errors.push(Error::verify(
                    "missing 'distinct', required for !DICompileUnit",
                ));
            }
            if file.is_none() {
                errors.push(Error::verify("'file' cannot be null on !DICompileUnit"));
            }
            if language & (1u64 << 63) == 0 && *language > 0xffff {
                errors.push(Error::verify(
                    "value for 'language' too large, limit is 65535",
                ));
            }
            if *emission_kind > 3 {
                errors.push(Error::verify("value for 'emissionKind' too large"));
            }
        }
        DebugKind::Subprogram { ty, sp_flags, .. } => {
            if ty.is_none() {
                errors.push(Error::verify("'type' cannot be null on !DISubprogram"));
            }
            if *sp_flags & (1 << 3) != 0 && !node.distinct {
                errors.push(Error::verify(
                    "missing 'distinct', required for !DISubprogram that is a Definition",
                ));
            }
        }
        DebugKind::DerivedType { tag, .. } => {
            if *tag == 0 || *tag > 0xffff {
                errors.push(Error::verify("invalid or missing 'tag' on !DIDerivedType"));
            }
        }
        DebugKind::CompositeType { tag, .. } => {
            if *tag == 0 || *tag > 0xffff {
                errors.push(Error::verify(
                    "invalid or missing 'tag' on !DICompositeType",
                ));
            }
        }
        DebugKind::ImportedEntity { tag, scope, .. } => {
            if *tag == 0 || *tag > 0xffff {
                errors.push(Error::verify(
                    "invalid or missing 'tag' on !DIImportedEntity",
                ));
            }
            if scope.is_none() {
                errors.push(Error::verify(
                    "missing required field 'scope' on !DIImportedEntity",
                ));
            }
        }
        DebugKind::LexicalBlock { scope, .. } => {
            if scope.is_none() {
                errors.push(Error::verify(
                    "missing required field 'scope' on !DILexicalBlock",
                ));
            }
        }
        DebugKind::LexicalBlockFile { scope, .. } => {
            if scope.is_none() {
                errors.push(Error::verify(
                    "missing required field 'scope' on !DILexicalBlockFile",
                ));
            }
        }
        DebugKind::LocalVariable { scope, arg, .. } => {
            if scope.is_none() {
                errors.push(Error::verify(
                    "missing required field 'scope' on !DILocalVariable",
                ));
            }
            if *arg > 0xffff {
                errors.push(Error::verify("value for 'arg' too large, limit is 65535"));
            }
        }
        DebugKind::GlobalVariable { name, .. } => {
            if let Some(name) = name
                && matches!(module.metadata(*name), Metadata::String(bytes) if bytes.is_empty())
            {
                errors.push(Error::verify("'name' cannot be empty on !DIGlobalVariable"));
            }
        }
        DebugKind::Generic { tag, .. } if *tag == 0 || *tag > 0xffff => {
            errors.push(Error::verify("invalid or missing 'tag' on !GenericDINode"));
        }
        _ => {}
    }
}

pub(crate) fn di_expression_op_size(op: u64) -> usize {
    match op {
        0x70..=0x8f => 2,
        0x1001 | 0x1000 | 0x1006 | 0x1007 | 0x92 => 3,
        0x10 | 0x11 | 0x23 | 0x94 | 0x95 | 0x1002 | 0x1003 | 0x1005 | 0x90 => 2,
        _ => 1,
    }
}

pub(crate) fn valid_di_expression(elements: &[u64]) -> bool {
    let mut index = 0usize;
    while index < elements.len() {
        let op = elements[index];
        let size = di_expression_op_size(op);
        if index + size > elements.len() {
            return false;
        }
        match op {
            // DW_OP_lit*, DW_OP_reg* and DW_OP_breg*.
            0x30..=0x8f => {}
            0x1000 => return index + size == elements.len(),
            // DW_OP_deref_size and DW_OP_xderef_size: the size is one byte.
            0x94 | 0x95 => {
                if elements[index + 1] > u64::from(u8::MAX) {
                    return false;
                }
            }
            0x9f => {
                if index + size != elements.len() && elements[index + size] != 0x1000 {
                    return false;
                }
            }
            0x16 => {
                if elements.len() == 1 {
                    return false;
                }
            }
            0x1003 => {
                let first_op = if elements.len() >= 2 && elements[0] == 0x1005 && elements[1] == 0 {
                    2
                } else {
                    0
                };
                if index != first_op || elements[index + 1] != 1 {
                    return false;
                }
            }
            0x06 | 0x10 | 0x11 | 0x12 | 0x14 | 0x17 | 0x18 | 0x19 | 0x1a | 0x1b | 0x1c | 0x1d
            | 0x1e | 0x1f | 0x20 | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x29 | 0x2a
            | 0x2b | 0x2c | 0x2d | 0x2e | 0x90 | 0x92 | 0x97 | 0x1001 | 0x1002 | 0x1004
            | 0x1005 | 0x1006 | 0x1007 => {}
            _ => return false,
        }
        index += size;
    }
    true
}

fn is_fp_select_type(module: &Module, ty: TypeId) -> bool {
    let mut ty = ty;
    loop {
        match module.types.get(ty) {
            Type::Float(_) => return true,
            Type::Vector { elem, .. } => return matches!(module.types.get(*elem), Type::Float(_)),
            Type::Array { elem, .. } => ty = *elem,
            _ => return false,
        }
    }
}

fn is_fp_scalar_or_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Float(_) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Float(_)),
        _ => false,
    }
}

/// For every type, whether it reaches a cycle through what it contains
/// directly (array and vector elements, struct fields). One depth-first walk
/// with an explicit stack covers every type: asking each named struct on its
/// own was cubic in the length of a chain of structs (8,000 took 8.9 s), and
/// recursion would overflow the stack on a long one.
fn types_reaching_a_cycle(types: &TypeTable) -> Vec<bool> {
    const UNSEEN: u8 = 0;
    const ON_STACK: u8 = 1;
    const DONE: u8 = 2;
    let child = |ty: TypeId, index: usize| match types.get(ty) {
        Type::Array { elem, .. } | Type::Vector { elem, .. } => (index == 0).then_some(*elem),
        Type::Struct { fields, .. } => fields.get(index).copied(),
        _ => None,
    };
    let mut state = vec![UNSEEN; types.len()];
    let mut reaches = vec![false; types.len()];
    // (type, next child, reaches a cycle so far)
    let mut stack: Vec<(TypeId, usize, bool)> = Vec::new();
    for (root, _) in types.iter() {
        if state[root as usize] != UNSEEN {
            continue;
        }
        state[root as usize] = ON_STACK;
        stack.push((root, 0, false));
        while let Some(frame) = stack.last_mut() {
            let (ty, next, _) = *frame;
            match child(ty, next) {
                Some(field) => {
                    frame.1 += 1;
                    match state.get(field as usize) {
                        Some(&UNSEEN) => {
                            state[field as usize] = ON_STACK;
                            stack.push((field, 0, false));
                        }
                        // A back edge: `field` contains `ty`.
                        Some(&ON_STACK) => frame.2 = true,
                        Some(_) => frame.2 |= reaches[field as usize],
                        None => {}
                    }
                }
                None => {
                    let Some((ty, _, cycle)) = stack.pop() else {
                        break;
                    };
                    state[ty as usize] = DONE;
                    reaches[ty as usize] = cycle;
                    if let Some(parent) = stack.last_mut() {
                        parent.2 |= cycle;
                    }
                }
            }
        }
    }
    reaches
}

/// Whether `Intrinsic::isSignatureValid` accepts a function named like an
/// intrinsic, as far as this port checks signatures.
pub(crate) fn intrinsic_signature_is_valid(module: &Module, function: &Function) -> bool {
    // A placeholder has no type yet.
    if !module.types.is_valid(function.ty) {
        return false;
    }
    let Type::Function { ret, params, .. } = module.types.get(function.ty) else {
        return false;
    };
    let mut errors = Vec::new();
    verify_intrinsic_signature(module, function, *ret, params, &mut errors);
    errors.is_empty()
}

/// `Intrinsic::isSignatureValid`'s message for llvm.ctlz and llvm.cttz,
/// `[llvm_anyint_ty] (LLVMMatchType<0>, llvm_i1_ty)`, or `None` when the
/// signature is valid.
pub(crate) fn bit_count_signature_error(
    module: &Module,
    ret: TypeId,
    params: &[TypeId],
    varargs: bool,
) -> Option<String> {
    let types = &module.types;
    if !is_int_or_int_vector(module, ret) {
        return Some(format!(
            "intrinsic return type (overload type 0) expected any integer or integer vector, but got {}",
            types.display(ret)
        ));
    }
    if params.len() != 2 {
        return Some(format!(
            "intrinsic has incorrect number of args. Expected 2, but got {}",
            params.len()
        ));
    }
    if params[0] != ret {
        return Some(format!(
            "intrinsic argument 0 type (matching overload type 0) expected {}, but got {}",
            types.display(ret),
            types.display(params[0])
        ));
    }
    if !matches!(types.get(params[1]), Type::Int(1)) {
        return Some(format!(
            "intrinsic argument 1 type expected i1, but got {}",
            types.display(params[1])
        ));
    }
    if varargs {
        return Some("intrinsic was defined with variable arguments!".to_string());
    }
    None
}

fn intrinsic_base_is(name: &str, base: &str) -> bool {
    name == base
        || name
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('.'))
}

fn is_int_or_int_vector(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Int(_) | Type::Byte(_) => true,
        Type::Vector { elem, .. } => module.types.get(*elem).int_bits().is_some(),
        _ => false,
    }
}

fn verify_intrinsic_signature(
    module: &Module,
    function: &Function,
    ret: TypeId,
    params: &[TypeId],
    errors: &mut Vec<VerifyError>,
) {
    let name = module.name(function.name);
    if !name.starts_with("llvm.") {
        return;
    }
    let unary_math = [
        "llvm.ceil",
        "llvm.floor",
        "llvm.trunc",
        "llvm.round",
        "llvm.roundeven",
        "llvm.nearbyint",
        "llvm.rint",
        "llvm.sqrt",
        "llvm.fabs",
        "llvm.sin",
        "llvm.cos",
        "llvm.exp",
        "llvm.exp2",
        "llvm.log",
        "llvm.log2",
        "llvm.log10",
    ];
    if ["llvm.memset", "llvm.memcpy", "llvm.memmove"]
        .iter()
        .any(|base| intrinsic_base_is(name, base))
    {
        if params.len() != 4 {
            errors.push(Error::verify(format!(
                "intrinsic has incorrect number of args. Expected 4, but got {}",
                params.len()
            )));
        }
        return;
    }
    if unary_math.iter().any(|base| intrinsic_base_is(name, base)) {
        if params.len() != 1 {
            errors.push(Error::verify(format!(
                "intrinsic has incorrect number of args. Expected 1, but got {}",
                params.len()
            )));
        } else if ret != params[0] || !is_fp_scalar_or_vector(module, ret) {
            errors.push(Error::verify(format!(
                "intrinsic @{name} must take and return the same floating-point type"
            )));
        }
        return;
    }
    if ["llvm.ctlz", "llvm.cttz"]
        .iter()
        .any(|base| intrinsic_base_is(name, base))
    {
        let varargs = matches!(
            module.types.get(function.ty),
            Type::Function { varargs: true, .. }
        );
        if let Some(message) = bit_count_signature_error(module, ret, params, varargs) {
            errors.push(Error::verify(message));
        }
        return;
    }
    if ["llvm.umax", "llvm.umin", "llvm.smax", "llvm.smin"]
        .iter()
        .any(|base| intrinsic_base_is(name, base))
    {
        if params.len() != 2 {
            errors.push(Error::verify(format!(
                "intrinsic @{name} expects two arguments"
            )));
        } else if ret != params[0] || params[0] != params[1] || !is_int_or_int_vector(module, ret) {
            errors.push(Error::verify(format!(
                "intrinsic @{name} must use the same integer type for its return and arguments"
            )));
        }
        return;
    }
    if name.starts_with("llvm.vector.reduce.fadd") {
        let valid = params.len() == 2
            && ret == params[0]
            && matches!(module.types.get(params[1]), Type::Vector { elem, .. } if *elem == ret)
            && is_fp_scalar_or_vector(module, ret);
        if !valid {
            errors.push(Error::verify(format!(
                "intrinsic @{name} must take a scalar accumulator and a matching vector"
            )));
        }
        return;
    }
    if name.starts_with("llvm.vector.deinterleave3") {
        let Type::Struct { fields, .. } = module.types.get(ret) else {
            errors.push(Error::verify(format!(
                "intrinsic @{name} must return a struct of three vectors"
            )));
            return;
        };
        let Some((input_elem, input_len, input_scalable)) = (params.len() == 1)
            .then(|| {
                if let Type::Vector {
                    elem,
                    len,
                    scalable,
                } = module.types.get(params[0])
                {
                    Some((*elem, *len, *scalable))
                } else {
                    None
                }
            })
            .flatten()
        else {
            errors.push(Error::verify(format!(
                "intrinsic @{name} must take one vector argument"
            )));
            return;
        };
        if fields.len() != 3 || input_len % 3 != 0 {
            errors.push(Error::verify(format!(
                "intrinsic @{name} requires three output vectors and an input vector length divisible by 3"
            )));
            return;
        }
        let expected_len = input_len / 3;
        let valid = fields.iter().all(|field| {
            matches!(
                module.types.get(*field),
                Type::Vector {
                    elem,
                    len,
                    scalable,
                } if *elem == input_elem && *len == expected_len && *scalable == input_scalable
            )
        });
        if !valid {
            errors.push(Error::verify(format!(
                "intrinsic @{name} output vectors must each be one third of the input vector"
            )));
        }
    }
}

fn is_first_class_type(module: &Module, ty: TypeId) -> bool {
    matches!(
        module.types.get(ty),
        Type::Int(_)
            | Type::Byte(_)
            | Type::Float(_)
            | Type::Pointer(_)
            | Type::Array { .. }
            | Type::Vector { .. }
            | Type::Struct { .. }
            | Type::X86Mmx
            | Type::Target { .. }
    )
}

fn scalar_shape(module: &Module, ty: TypeId) -> Option<(TypeId, Option<u32>)> {
    if !module.types.is_valid(ty) {
        return None;
    }
    match module.types.get(ty) {
        Type::Vector { elem, len, .. } => Some((*elem, Some(*len))),
        _ => Some((ty, None)),
    }
}

fn verify_cast(
    module: &Module,
    from: TypeId,
    to: TypeId,
    op: CastOp,
    errors: &mut Vec<VerifyError>,
) {
    if scalar_shape(module, from).is_none() {
        errors.push(Error::verify("cast source type is invalid"));
        return;
    }
    if scalar_shape(module, to).is_none() {
        errors.push(Error::verify("cast target type is invalid"));
        return;
    }
    if !cast_is_valid(module, op, from, to) {
        errors.push(Error::verify(format!(
            "invalid cast opcode for cast from '{}' to '{}'",
            module.types.display_bounded(from, 512),
            module.types.display_bounded(to, 512)
        )));
        return;
    }
    // Verifier::visitBitCastInst: the sizes under the module's data layout,
    // which castIsValid does not look at (a pointer and a byte may differ).
    // A TypeSize is a minimum width and a scalable flag; both must match.
    if op == CastOp::BitCast
        && (module.type_bit_width(from) != module.type_bit_width(to)
            || scalar_and_scalable(module, from).1 != scalar_and_scalable(module, to).1)
    {
        errors.push(Error::verify("Invalid bitcast"));
    }
}

/// The scalar type and LLVM's `ElementCount` of `ty`: `None` for a scalar,
/// `Some((len, scalable))` for a vector. LLVM encodes a scalar as a fixed
/// count of 0, which is only sound because it rejects zero-lane vectors;
/// keeping the shapes apart does not depend on every reader doing so.
fn element_count(module: &Module, ty: TypeId) -> (TypeId, Option<(u32, bool)>) {
    match module.types.get(ty) {
        Type::Vector {
            elem,
            len,
            scalable,
        } => (*elem, Some((*len, *scalable))),
        _ => (ty, None),
    }
}

/// `Type::getPrimitiveSizeInBits` of a scalar: 0 for pointers and other
/// types without a fixed primitive size. It never consults the data layout.
fn primitive_scalar_bits(module: &Module, scalar: TypeId) -> u32 {
    match module.types.get(scalar) {
        Type::Int(bits) | Type::Byte(bits) => *bits,
        Type::Float(kind) => kind.bits(),
        Type::X86Mmx => 64,
        _ => 0,
    }
}

/// `CastInst::castIsValid`: whether `op` may convert a `from` value to
/// `to`. Like LLVM's, it does not depend on the data layout, so the parser
/// can apply it before the layout is final; the verifier adds the size
/// check for bitcasts. It rejects aggregates before looking at any size,
/// so a self-referential struct is never measured.
pub(crate) fn cast_is_valid(module: &Module, op: CastOp, from: TypeId, to: TypeId) -> bool {
    let types = &module.types;
    if !types.is_valid(from) || !types.is_valid(to) {
        return false;
    }
    // isFirstClassType() && !isAggregateType().
    let simple = |ty: &Type| {
        !matches!(
            ty,
            Type::Void
                | Type::Function { .. }
                | Type::Struct { .. }
                | Type::Opaque
                | Type::Array { .. }
        )
    };
    if !simple(types.get(from)) || !simple(types.get(to)) {
        return false;
    }
    let (src_scalar, src_ec) = element_count(module, from);
    let (dst_scalar, dst_ec) = element_count(module, to);
    let src = types.get(src_scalar);
    let dst = types.get(dst_scalar);
    let int = |ty: &Type| matches!(ty, Type::Int(_));
    let fp = |ty: &Type| matches!(ty, Type::Float(_));
    let ptr = |ty: &Type| matches!(ty, Type::Pointer(_));
    let src_bits = || primitive_scalar_bits(module, src_scalar);
    let dst_bits = || primitive_scalar_bits(module, dst_scalar);
    match op {
        CastOp::Trunc => int(src) && int(dst) && src_ec == dst_ec && src_bits() > dst_bits(),
        CastOp::ZExt | CastOp::SExt => {
            int(src) && int(dst) && src_ec == dst_ec && src_bits() < dst_bits()
        }
        CastOp::FPTrunc => fp(src) && fp(dst) && src_ec == dst_ec && src_bits() > dst_bits(),
        CastOp::FPExt => fp(src) && fp(dst) && src_ec == dst_ec && src_bits() < dst_bits(),
        CastOp::UIToFP | CastOp::SIToFP => int(src) && fp(dst) && src_ec == dst_ec,
        CastOp::FPToUI | CastOp::FPToSI => fp(src) && int(dst) && src_ec == dst_ec,
        CastOp::PtrToAddr | CastOp::PtrToInt => src_ec == dst_ec && ptr(src) && int(dst),
        CastOp::IntToPtr => src_ec == dst_ec && int(src) && ptr(dst),
        CastOp::BitCast => {
            // isSingleValueType() and not a target extension type.
            let single = |ty: &Type| {
                matches!(
                    ty,
                    Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_) | Type::X86Mmx
                )
            };
            if !single(src) || !single(dst) {
                return false;
            }
            let byte = |ty: &Type| matches!(ty, Type::Byte(_));
            // Pointers convert to and from bytes of any width here.
            if (ptr(src) && byte(dst)) || (byte(src) && ptr(dst)) {
                return true;
            }
            match (src, dst) {
                (Type::Pointer(src_as), Type::Pointer(dst_as)) => {
                    src_as == dst_as
                        && match (src_ec, dst_ec) {
                            (Some(_), Some(_)) => src_ec == dst_ec,
                            (Some(ec), None) | (None, Some(ec)) => ec == (1, false),
                            (None, None) => true,
                        }
                }
                (Type::Pointer(_), _) | (_, Type::Pointer(_)) => false,
                // getPrimitiveSizeInBits of the whole types, scalable or not.
                _ => {
                    let total = |bits: u32, ec: Option<(u32, bool)>| {
                        let (len, scalable) = ec.unwrap_or((1, false));
                        (u64::from(bits) * u64::from(len), scalable)
                    };
                    total(src_bits(), src_ec) == total(dst_bits(), dst_ec)
                }
            }
        }
        CastOp::AddrSpaceCast => match (src, dst) {
            (Type::Pointer(src_as), Type::Pointer(dst_as)) => src_as != dst_as && src_ec == dst_ec,
            _ => false,
        },
    }
}

/// The field a GEP struct index selects: a constant integer, or a vector
/// whose lanes all select the same field (an integer splat, a
/// `zeroinitializer`, or equal elements), as C++ takes a splat's value.
/// The verifier and the bitcode reader's type IDs share it.
pub fn gep_struct_index(module: &Module, operand: &Operand) -> Option<u128> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    match &module.constant(id).kind {
        ConstKind::Int(value) => Some(*value),
        ConstKind::ZeroInitializer => Some(0),
        ConstKind::Aggregate(values) => {
            let mut result = None;
            for value in values {
                let ConstKind::Int(value) = module.constant(*value).kind else {
                    return None;
                };
                if result.is_some_and(|result| result != value) {
                    return None;
                }
                result = Some(value);
            }
            result
        }
        _ => None,
    }
}

fn verify_gep(
    module: &Module,
    result_ty: Option<TypeId>,
    source_ty: TypeId,
    ptr_ty: TypeId,
    indices: &[GepIndex],
    errors: &mut Vec<VerifyError>,
) {
    if !module.types.is_valid(source_ty) {
        errors.push(Error::verify("getelementptr source type is invalid"));
        return;
    }
    if !module.types.is_valid(ptr_ty) {
        errors.push(Error::verify("getelementptr pointer type is invalid"));
        return;
    }
    let base_len = match module.types.get(ptr_ty) {
        Type::Pointer(_) => None,
        Type::Vector { elem, len, .. } if matches!(module.types.get(*elem), Type::Pointer(_)) => {
            Some(*len)
        }
        _ => {
            errors.push(Error::verify("getelementptr base is not a pointer"));
            return;
        }
    };
    let mut vector_len = base_len;
    let mut current = source_ty;
    for (position, index) in indices.iter().enumerate() {
        if !module.types.is_valid(index.ty) {
            errors.push(Error::verify("getelementptr index type is invalid"));
            return;
        }
        let (index_scalar, index_len) = match module.types.get(index.ty) {
            Type::Vector { elem, len, .. } => (*elem, Some(*len)),
            _ => (index.ty, None),
        };
        if !module.types.get(index_scalar).is_integer() {
            errors.push(Error::verify("getelementptr index is not an integer"));
            return;
        }
        if let Some(len) = index_len {
            if vector_len.is_some_and(|expected| expected != len) {
                errors.push(Error::verify(
                    "getelementptr vector index has a wrong number of elements",
                ));
                return;
            }
            vector_len = Some(len);
        }
        if position == 0 {
            continue;
        }
        match module.types.get(current) {
            Type::Array { elem, .. } => current = *elem,
            Type::Vector { elem, .. } => current = *elem,
            Type::Struct { fields, .. } => {
                if module.types.get(index_scalar).int_bits() != Some(32)
                    || matches!(
                        module.types.get(index.ty),
                        Type::Vector { scalable: true, .. }
                    )
                {
                    errors.push(Error::verify("invalid getelementptr indices"));
                    return;
                }
                let Some(value) = gep_struct_index(module, &index.value) else {
                    errors.push(Error::verify(
                        "getelementptr struct index is not a constant integer",
                    ));
                    return;
                };
                let Some(field) = usize::try_from(value)
                    .ok()
                    .and_then(|value| fields.get(value))
                else {
                    errors.push(Error::verify("invalid getelementptr indices"));
                    return;
                };
                current = *field;
            }
            _ => {
                errors.push(Error::verify("invalid getelementptr indices"));
                return;
            }
        }
    }
    if let Some(result_ty) = result_ty {
        let valid = match module.types.get(result_ty) {
            Type::Pointer(_) => vector_len.is_none(),
            Type::Vector { elem, len, .. } => {
                matches!(module.types.get(*elem), Type::Pointer(_)) && vector_len == Some(*len)
            }
            _ => false,
        };
        if !valid {
            errors.push(Error::verify(
                "getelementptr result is not a pointer of the right shape",
            ));
        }
    }
}

fn verify_attachments(
    module: &Module,
    nodes: impl IntoIterator<Item = MetadataId>,
    errors: &mut Vec<VerifyError>,
) {
    for node in nodes {
        if !matches!(
            module.metadata(node),
            Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
        ) {
            errors.push(Error::verify(
                "metadata attachment references a non-node entry",
            ));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum AttrSlot {
    Function,
    Call,
    Return,
    Param,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AttrIdentity {
    group: Option<u32>,
    ptr: usize,
    len: usize,
}

fn attr_identity(attrs: &[Attribute]) -> AttrIdentity {
    let group = (attrs.len() == 1)
        .then(|| group_ref_number(&attrs[0].0))
        .flatten();
    AttrIdentity {
        group,
        ptr: if group.is_some() || attrs.is_empty() {
            0
        } else {
            attrs.as_ptr() as usize
        },
        len: attrs.len(),
    }
}

const IMMARG_CACHE_LEN: usize = 16;
const ATTR_CACHE_LEN: usize = 32;

fn attr_cache_slot(identity: AttrIdentity) -> usize {
    let group = identity.group.map_or(0, |number| number as usize);
    (identity.ptr.wrapping_mul(0x9e37_79b1) ^ identity.len.rotate_left(7) ^ group)
        & (ATTR_CACHE_LEN - 1)
}

fn expanded_slot(key: (AttrSlot, Option<TypeId>, usize, usize)) -> usize {
    let (slot, ty, ptr, len) = key;
    let tag = match slot {
        AttrSlot::Function => 1,
        AttrSlot::Call => 2,
        AttrSlot::Return => 3,
        AttrSlot::Param => 4,
    };
    (ptr.wrapping_mul(0x9e37_79b1)
        ^ len.rotate_left(7)
        ^ (ty.unwrap_or(u32::MAX) as usize).rotate_left(13)
        ^ tag)
        & (ATTR_CACHE_LEN - 1)
}

fn expanded_set_slot(key: (usize, usize, usize)) -> usize {
    let (a, b, c) = key;
    (a.wrapping_mul(0x9e37_79b1) ^ b.rotate_left(7) ^ c.rotate_left(13)) & (ATTR_CACHE_LEN - 1)
}

#[derive(Clone, Copy, Default)]
struct ImmargCacheEntry {
    key: Option<AttrIdentity>,
    immarg: bool,
    range: Option<(i128, i128)>,
}

#[derive(Clone, Copy, Default)]
struct BoolCacheEntry {
    key: Option<AttrIdentity>,
    value: bool,
}

#[derive(Default)]
struct AttrBoolCache {
    entries: [BoolCacheEntry; ATTR_CACHE_LEN],
}

impl AttrBoolCache {
    fn get_or_insert_with(
        &mut self,
        identity: AttrIdentity,
        compute: impl FnOnce() -> bool,
    ) -> bool {
        let cached = self.entries[attr_cache_slot(identity)];
        if cached.key == Some(identity) {
            return cached.value;
        }
        let value = compute();
        self.entries[attr_cache_slot(identity)] = BoolCacheEntry {
            key: Some(identity),
            value,
        };
        value
    }
}

/// `ParamKinds` per attribute list, cached like `AttrBoolCache`.
#[derive(Default)]
struct AttrKindsCache {
    entries: [(Option<AttrIdentity>, ParamKinds); ATTR_CACHE_LEN],
}

/// The parameter attributes `Verifier::verifyFunctionAttrs` limits to one
/// parameter, to one position, or to intrinsics, as bits.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ParamKinds(u16);

impl ParamKinds {
    const NEST: u16 = 1;
    const RETURNED: u16 = 1 << 1;
    const SRET: u16 = 1 << 2;
    const SWIFTSELF: u16 = 1 << 3;
    const SWIFTASYNC: u16 = 1 << 4;
    const SWIFTERROR: u16 = 1 << 5;
    const INALLOCA: u16 = 1 << 6;
    const IMMARG: u16 = 1 << 7;
    const ELEMENTTYPE: u16 = 1 << 8;

    const fn has(self, kind: u16) -> bool {
        self.0 & kind != 0
    }
}

/// The `ParamKinds` bit of one attribute's text.
fn param_kind_bit(text: &str) -> u16 {
    match text.split(['(', ' ', '=']).next().unwrap_or("") {
        "nest" => ParamKinds::NEST,
        "returned" => ParamKinds::RETURNED,
        "sret" => ParamKinds::SRET,
        "swiftself" => ParamKinds::SWIFTSELF,
        "swiftasync" => ParamKinds::SWIFTASYNC,
        "swifterror" => ParamKinds::SWIFTERROR,
        "inalloca" => ParamKinds::INALLOCA,
        "immarg" => ParamKinds::IMMARG,
        "elementtype" => ParamKinds::ELEMENTTYPE,
        _ => 0,
    }
}

/// The `ParamKinds` of one parameter's attributes, groups included. Each
/// call site has its own list, so a miss reads the texts in place and
/// collects group texts only when the list names a group.
fn param_kinds(module: &Module, attrs: &[Attribute], checked: &mut AttrCheckCache) -> ParamKinds {
    if attrs.is_empty() {
        return ParamKinds::default();
    }
    let identity = attr_identity(attrs);
    let slot = attr_cache_slot(identity);
    let (key, kinds) = checked.param_kinds.entries[slot];
    if key == Some(identity) {
        return kinds;
    }
    let mut bits = 0;
    let mut groups = false;
    for attr in attrs {
        if is_group_ref(&attr.0) {
            groups = true;
        } else {
            bits |= param_kind_bit(attr.0.trim());
        }
    }
    if groups {
        let mut texts = Vec::new();
        for attr in attrs {
            if let Some(number) = group_ref_number(&attr.0) {
                collect_group_texts(module, number, 1, &mut texts);
            }
        }
        for text in texts {
            bits |= param_kind_bit(text);
        }
    }
    let kinds = ParamKinds(bits);
    checked.param_kinds.entries[slot] = (Some(identity), kinds);
    kinds
}

/// The allockind mask of a function's or call's attributes. LLParser merges
/// the groups over the attributes written directly, whatever their order, so
/// the last group that has one wins. Each group is read once.
fn allockind_mask(
    module: &Module,
    attrs: &[Attribute],
    checked: &mut AttrCheckCache,
) -> Option<u64> {
    let mut direct = None;
    let mut grouped = None;
    for attr in attrs {
        let text = attr.0.trim();
        if let Some(number) = group_ref_number(text) {
            let found = *checked.allockind_groups.entry(number).or_insert_with(|| {
                let mut texts = Vec::new();
                collect_group_texts(module, number, 1, &mut texts);
                texts
                    .iter()
                    .rev()
                    .find(|text| text.starts_with("allockind("))
                    .and_then(|text| crate::attrs::parse_allockind(text))
            });
            grouped = found.or(grouped);
        } else if text.starts_with("allockind(") {
            direct = crate::attrs::parse_allockind(text).or(direct);
        }
    }
    grouped.or(direct)
}

/// Verifier::verifyFunctionAttrs on `allockind`, for a function or a call
/// returning `ret`. Like C++'s `CheckFailed`, every failure is reported.
fn verify_allockind(
    module: &Module,
    attrs: &[Attribute],
    ret: TypeId,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if attrs.is_empty() {
        return;
    }
    let Some(mask) = allockind_mask(module, attrs, checked) else {
        return;
    };
    let void_or_int = matches!(module.types.get(ret), Type::Void | Type::Int(_));
    for message in crate::attrs::allockind_errors(mask, void_or_int) {
        errors.push(without_dump(Error::verify(format!(
            "{message} in {context}"
        ))));
    }
}

/// `Type::canLosslesslyBitCastTo`, for the `returned` attribute. Vectors of
/// pointers have no primitive size in LLVM, so any two of them compare
/// equal; llvm-rs has no `x86_amx` type.
fn can_losslessly_bitcast(module: &Module, from: TypeId, to: TypeId) -> bool {
    if from == to {
        return true;
    }
    let size = |ty: TypeId| match module.types.get(ty) {
        Type::Void | Type::Function { .. } => None,
        Type::Vector {
            elem,
            len,
            scalable,
        } => Some(Some((
            u64::from(primitive_scalar_bits(module, *elem)) * u64::from(*len),
            *scalable,
        ))),
        _ => Some(None),
    };
    match (size(from), size(to)) {
        (Some(Some(from)), Some(Some(to))) => from == to,
        _ => false,
    }
}

/// The parameter checks of `Verifier::verifyFunctionAttrs`, for a function
/// or for the fixed arguments of a call: `immarg` only on intrinsics,
/// `elementtype` only on intrinsics and inline asm, at most one parameter
/// with each of nest, returned, sret, swiftself, swiftasync and swifterror,
/// `returned` only where the value can be the return value, sret on the
/// first or second parameter and inalloca on the last. Like C++'s `Check`,
/// the first failure ends them. Returns the kinds of every parameter, for
/// the variadic arguments of a call.
#[allow(clippy::too_many_arguments)]
fn verify_parameter_kinds<'a>(
    module: &Module,
    params: impl ExactSizeIterator<Item = (&'a [Attribute], TypeId)>,
    ret: TypeId,
    is_intrinsic: bool,
    is_inline_asm: bool,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) -> ParamKinds {
    let count = params.len();
    let mut seen = ParamKinds::default();
    let mut failed = false;
    for (index, (attrs, ty)) in params.enumerate() {
        let kinds = param_kinds(module, attrs, checked);
        if kinds == ParamKinds::default() {
            continue;
        }
        if failed {
            seen.0 |= kinds.0;
            continue;
        }
        let twice = |kind| kinds.has(kind) && seen.has(kind);
        let message = if !is_intrinsic && kinds.has(ParamKinds::IMMARG) {
            Some("immarg attribute only applies to intrinsics")
        } else if !is_intrinsic && !is_inline_asm && kinds.has(ParamKinds::ELEMENTTYPE) {
            Some("Attribute 'elementtype' can only be applied to intrinsics and inline asm.")
        } else if twice(ParamKinds::NEST) {
            Some("More than one parameter has attribute nest!")
        } else if twice(ParamKinds::RETURNED) {
            Some("More than one parameter has attribute returned!")
        } else if kinds.has(ParamKinds::RETURNED) && !can_losslessly_bitcast(module, ty, ret) {
            Some("Incompatible argument and return types for 'returned' attribute")
        } else if twice(ParamKinds::SRET) {
            Some("Cannot have multiple 'sret' parameters!")
        } else if kinds.has(ParamKinds::SRET) && index > 1 {
            Some("Attribute 'sret' is not on first or second parameter!")
        } else if twice(ParamKinds::SWIFTSELF) {
            Some("Cannot have multiple 'swiftself' parameters!")
        } else if twice(ParamKinds::SWIFTASYNC) {
            Some("Cannot have multiple 'swiftasync' parameters!")
        } else if twice(ParamKinds::SWIFTERROR) {
            Some("Cannot have multiple 'swifterror' parameters!")
        } else if kinds.has(ParamKinds::INALLOCA) && index + 1 != count {
            Some("inalloca isn't on the last parameter!")
        } else {
            None
        };
        if let Some(message) = message {
            errors.push(Error::verify(format!("{message} in {context}")));
            failed = true;
        }
        seen.0 |= kinds.0;
    }
    seen
}

struct AttrSetCache<K: Copy + Eq> {
    entries: [Option<K>; ATTR_CACHE_LEN],
}

impl<K: Copy + Eq> Default for AttrSetCache<K> {
    fn default() -> Self {
        Self {
            entries: [None; ATTR_CACHE_LEN],
        }
    }
}

impl<K: Copy + Eq> AttrSetCache<K> {
    fn contains(&self, key: K, slot: usize) -> bool {
        self.entries[slot] == Some(key)
    }

    fn insert(&mut self, key: K, slot: usize) {
        self.entries[slot] = Some(key);
    }
}

#[derive(Default)]
struct AttrCheckCache {
    groups: FastHashSet<(AttrSlot, Option<u32>, u32)>,
    sets: FastHashSet<(u32, usize)>,
    group_effective: FastHashMap<u32, (Option<String>, Option<String>)>,
    expanded: AttrSetCache<(AttrSlot, Option<TypeId>, usize, usize)>,
    expanded_sets: AttrSetCache<(usize, usize, usize)>,
    immarg_cache: [ImmargCacheEntry; IMMARG_CACHE_LEN],
    captures_ret_only: AttrBoolCache,
    element_type: AttrBoolCache,
    param_kinds: AttrKindsCache,
    /// The allockind mask each attribute group sets, if any.
    allockind_groups: FastHashMap<u32, Option<u64>>,
}

fn verify_function_attributes(
    module: &Module,
    function: &Function,
    ret: TypeId,
    params: &[TypeId],
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let before = errors.len();
    verify_attribute_set(
        module,
        &function.attrs,
        function.param_count(),
        function,
        None,
        checked,
        errors,
    );
    // An allocsize error ends verifyFunctionAttrs before it reads allockind.
    let allocsize_failed = errors[before..]
        .iter()
        .any(|error| error.message.starts_with("'allocsize'"));
    let context = format!("@{}", module.name(function.name));
    verify_attribute_slot(
        module,
        &function.attrs,
        AttrSlot::Function,
        None,
        &context,
        checked,
        errors,
    );
    verify_attribute_slot(
        module,
        &function.ret_attrs,
        AttrSlot::Return,
        Some(ret),
        &context,
        checked,
        errors,
    );
    for (index, ty) in params.iter().enumerate() {
        verify_attribute_slot(
            module,
            function.param_attrs(index),
            AttrSlot::Param,
            Some(*ty),
            &context,
            checked,
            errors,
        );
        verify_captures_ret(
            module,
            function.param_attrs(index),
            ret,
            &context,
            checked,
            errors,
        );
    }
    // Verifier::visitFunction checks `hasStructRetAttr` (sret on the first
    // or second parameter) before the attributes themselves.
    let sret = (0..params.len().min(2)).any(|index| {
        param_kinds(module, function.param_attrs(index), checked).has(ParamKinds::SRET)
    });
    if sret && !module.types.get(ret).is_void() {
        errors.push(Error::verify(format!(
            "Invalid struct return type! in {context}"
        )));
    }
    verify_parameter_kinds(
        module,
        params
            .iter()
            .enumerate()
            .map(|(index, ty)| (function.param_attrs(index), *ty)),
        ret,
        module.name(function.name).starts_with("llvm."),
        false,
        &context,
        checked,
        errors,
    );
    if !allocsize_failed {
        verify_allockind(module, &function.attrs, ret, &context, checked, errors);
    }
}

/// Verifier::verifyFunctionAttrs: a parameter that is captured through the
/// return value, beyond what it captures otherwise, needs a pointer return.
fn verify_captures_ret(
    module: &Module,
    attrs: &[Attribute],
    ret: TypeId,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if attrs.is_empty() {
        return;
    }
    let ret_only = checked
        .captures_ret_only
        .get_or_insert_with(attr_identity(attrs), || {
            effective_attribute(module, attrs, "captures")
                .as_deref()
                .is_some_and(captures_ret_only)
        });
    if ret_only && !matches!(module.types.get(ret), Type::Pointer(_)) {
        errors.push(Error::verify(format!(
            "Attribute 'captures(ret: ...)' requires a pointer return type in {context}"
        )));
    }
}

/// `capturesAnything(getRetComponents() & ~getOtherComponents())` for a
/// `captures(...)` attribute as the parser accepted it.
fn captures_ret_only(text: &str) -> bool {
    let Some(inner) = text
        .trim()
        .strip_prefix("captures(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    // address_is_null, address (with address_is_null), read_provenance,
    // provenance (with read_provenance).
    let component = |word: &str| match word {
        "address_is_null" => 1u8,
        "address" => 3,
        "read_provenance" => 4,
        "provenance" => 12,
        _ => 0,
    };
    let mut other = 0u8;
    let mut ret = None::<u8>;
    for part in inner.split(',') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("ret:") {
            ret = Some(component(rest.trim()));
        } else if let Some(bits) = ret.as_mut() {
            *bits |= component(part);
        } else {
            other |= component(part);
        }
    }
    ret.is_some_and(|ret| ret & !other != 0)
}

fn verify_masked_memory_alignment(module: &Module, data: &CallData, errors: &mut Vec<VerifyError>) {
    let OperandKind::Function(id) = data.callee.kind() else {
        return;
    };
    let Some(function) = module.functions.try_get(id) else {
        return;
    };
    let name = module.name(function.name);
    let alignment_index =
        if name.starts_with("llvm.masked.store") || name.starts_with("llvm.masked.scatter") {
            2
        } else if name.starts_with("llvm.masked.load") || name.starts_with("llvm.masked.gather") {
            1
        } else {
            return;
        };
    let Some(arg) = data.args.get(alignment_index) else {
        return;
    };
    let Some(value) = signed_constant_value(module, *arg) else {
        return;
    };
    if value <= 0 || !(value as u128).is_power_of_two() {
        errors.push(Error::verify(
            "invalid alignment argument for masked memory intrinsic",
        ));
    }
}

/// Verifier::visitIntrinsicCall for `llvm.is.fpclass`: the test mask has
/// only the ten FPClassTest bits. C++ reports it with no value after it.
fn verify_is_fpclass_mask(module: &Module, data: &CallData, errors: &mut Vec<VerifyError>) {
    let OperandKind::Function(id) = data.callee.kind() else {
        return;
    };
    let Some(function) = module.functions.try_get(id) else {
        return;
    };
    if !intrinsic_base_is(module.name(function.name), "llvm.is.fpclass") {
        return;
    }
    let Some(OperandKind::Const(mask)) = data.args.get(1).map(|arg| arg.kind()) else {
        return;
    };
    if let ConstKind::Int(value) = module.constant(mask).kind
        && value & !0x3ff != 0
    {
        errors.push(without_dump(Error::verify(
            "unsupported bits for llvm.is.fpclass test mask",
        )));
    }
}

/// Verifier::visitCallBase: the arguments match the call's function type.
/// Returns false, as C++ stops checking the call, when they do not.
fn verify_call_signature(
    module: &Module,
    data: &CallData,
    result_ty: Option<TypeId>,
    errors: &mut Vec<VerifyError>,
) -> bool {
    match call_signature_error(module, data, result_ty) {
        Some(message) => {
            errors.push(Error::verify(message));
            false
        }
        None => true,
    }
}

/// Verifier::visitInstruction: whether an invoke may call `name`. Anything
/// that is not an intrinsic may be invoked; of the intrinsics, only these.
fn invokable_intrinsic(name: &str) -> bool {
    // Overloaded ones carry a type suffix after a dot.
    const INVOKABLE: [&str; 17] = [
        "llvm.donothing",
        "llvm.seh.try.begin",
        "llvm.seh.try.end",
        "llvm.seh.scope.begin",
        "llvm.seh.scope.end",
        "llvm.coro.resume",
        "llvm.coro.destroy",
        "llvm.coro.await.suspend.void",
        "llvm.coro.await.suspend.bool",
        "llvm.coro.await.suspend.handle",
        "llvm.experimental.patchpoint.void",
        "llvm.experimental.patchpoint",
        "llvm.fake.use",
        "llvm.experimental.gc.statepoint",
        "llvm.wasm.throw",
        "llvm.wasm.rethrow",
        "llvm.bpf.unwind.exit",
    ];
    !name.starts_with("llvm.")
        || INVOKABLE.iter().any(|base| {
            name.strip_prefix(base)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
}

/// The first signature error visitCallBase reports for a call, if any.
fn call_signature_error(
    module: &Module,
    data: &CallData,
    result_ty: Option<TypeId>,
) -> Option<&'static str> {
    let Type::Function {
        ret,
        params,
        varargs,
    } = module.types.get(data.fn_ty)
    else {
        // check_callee_pointer and the inline asm checks report this.
        return None;
    };
    // A C++ call's type is its function type's return type by
    // construction. Here the call keeps both and its result slot apart: the
    // bitcode writer encodes the function type but numbers values by the
    // slots, so a mismatch would shift every later operand.
    if *ret != data.ret_ty {
        return Some("call return type does not match its function type");
    }
    let result_ok = match module.types.get(data.ret_ty) {
        Type::Void => result_ty.is_none(),
        _ => result_ty == Some(data.ret_ty),
    };
    if !result_ok {
        return Some("call result does not match its return type");
    }
    if *varargs && data.args.len() < params.len() {
        return Some("Called function requires more parameters than were provided!");
    }
    if !*varargs && data.args.len() != params.len() {
        return Some("Incorrect number of arguments passed to called function!");
    }
    if params
        .iter()
        .zip(&data.args)
        .any(|(&param, arg)| param != arg.ty)
    {
        return Some("Call parameter type does not match function signature!");
    }
    // A call to an intrinsic must use the declaration's exact type: the
    // parser upgrades legacy declarations' calls, never a call alone.
    if let OperandKind::Function(id) = data.callee.kind()
        && let Some(function) = module.functions.try_get(id)
        && module.types.is_valid(function.ty)
        && function.ty != data.fn_ty
        && module.name(function.name).starts_with("llvm.")
    {
        return Some("Intrinsic called with incompatible signature");
    }
    None
}

fn verify_call_attributes(
    module: &Module,
    data: &CallData,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    verify_attribute_slot(
        module,
        &data.attrs,
        AttrSlot::Call,
        None,
        context,
        checked,
        errors,
    );
    verify_attribute_slot(
        module,
        &data.ret_attrs,
        AttrSlot::Return,
        Some(data.ret_ty),
        context,
        checked,
        errors,
    );
    // verifyFunctionAttrs checks the parameters of a variadic call's
    // function type; the variadic arguments get only their own attribute
    // checks.
    let fixed = match module.types.get(data.fn_ty) {
        Type::Function {
            params,
            varargs: true,
            ..
        } => params.len(),
        _ => data.args.len(),
    };
    for (index, arg) in data.args.iter().enumerate() {
        let Some(attrs) = data.arg_attrs.get(index) else {
            continue;
        };
        verify_attribute_slot(
            module,
            attrs,
            AttrSlot::Param,
            Some(arg.ty),
            context,
            checked,
            errors,
        );
        if index < fixed {
            verify_captures_ret(module, attrs, data.ret_ty, context, checked, errors);
        }
    }
    if data.arg_attrs.iter().any(|attrs| !attrs.is_empty()) {
        verify_call_parameter_kinds(module, data, fixed, context, checked, errors);
    }
    verify_allockind(module, &data.attrs, data.ret_ty, context, checked, errors);
    verify_immarg_operands(module, data, context, checked, errors);
}

/// `verifyFunctionAttrs` on a call's fixed arguments, then the checks
/// `Verifier::visitCallBase` makes on its variadic ones.
fn verify_call_parameter_kinds(
    module: &Module,
    data: &CallData,
    fixed: usize,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    // `getCalledFunction`: a direct callee whose type is the call's.
    let callee_name = match data.callee.kind() {
        OperandKind::Function(callee) => module
            .functions
            .try_get(callee)
            .filter(|function| function.ty == data.fn_ty)
            .map(|function| module.name(function.name)),
        _ => None,
    };
    let is_inline_asm = matches!(
        data.callee.kind(),
        OperandKind::Const(callee) if matches!(
            module.constants.try_get(callee).map(|constant| &constant.kind),
            Some(ConstKind::InlineAsm(_))
        )
    );
    let attrs_of = |index: usize| {
        data.arg_attrs
            .get(index)
            .map_or(&[][..], |attrs| attrs.as_slice())
    };
    let fixed = fixed.min(data.args.len());
    let mut seen = verify_parameter_kinds(
        module,
        data.args[..fixed]
            .iter()
            .enumerate()
            .map(|(index, arg)| (attrs_of(index), arg.ty)),
        data.ret_ty,
        callee_name.is_some_and(|name| name.starts_with("llvm.")),
        is_inline_asm,
        context,
        checked,
        errors,
    );
    // A statepoint's variadic arguments carry the wrapped call's sret.
    let statepoint = || {
        callee_name.is_some_and(|name| {
            name == "llvm.experimental.gc.statepoint"
                || name.starts_with("llvm.experimental.gc.statepoint.")
        })
    };
    for (index, arg) in data.args.iter().enumerate().skip(fixed) {
        let kinds = param_kinds(module, attrs_of(index), checked);
        let message = if kinds.has(ParamKinds::NEST) && seen.has(ParamKinds::NEST) {
            Some("More than one parameter has attribute nest!")
        } else if kinds.has(ParamKinds::RETURNED) && seen.has(ParamKinds::RETURNED) {
            Some("More than one parameter has attribute returned!")
        } else if kinds.has(ParamKinds::RETURNED)
            && !can_losslessly_bitcast(module, arg.ty, data.ret_ty)
        {
            Some("Incompatible argument and return types for 'returned' attribute")
        } else if kinds.has(ParamKinds::SRET) && !statepoint() {
            Some("Attribute 'sret' cannot be used for vararg call arguments!")
        } else if kinds.has(ParamKinds::INALLOCA) && index + 1 != data.args.len() {
            Some("inalloca isn't on the last argument!")
        } else {
            None
        };
        if let Some(message) = message {
            errors.push(Error::verify(format!("{message} in {context}")));
            return;
        }
        seen.0 |= kinds.0 & (ParamKinds::NEST | ParamKinds::RETURNED);
    }
}

fn immarg_info(
    module: &Module,
    attrs: &[Attribute],
    checked: &mut AttrCheckCache,
) -> (bool, Option<(i128, i128)>) {
    if attrs.is_empty() {
        return (false, None);
    }
    let identity = attr_identity(attrs);
    let slot = attr_cache_slot(identity) & (IMMARG_CACHE_LEN - 1);
    let cached = checked.immarg_cache[slot];
    if cached.key == Some(identity) {
        return (cached.immarg, cached.range);
    }
    let (immarg, range) = collect_immarg_info(module, attrs);
    checked.immarg_cache[slot] = ImmargCacheEntry {
        key: Some(identity),
        immarg,
        range,
    };
    (immarg, range)
}

fn collect_immarg_info(module: &Module, attrs: &[Attribute]) -> (bool, Option<(i128, i128)>) {
    let mut immarg = false;
    let mut range = None;
    for attr in attrs {
        scan_immarg_text(&attr.0, &mut immarg, &mut range);
    }
    for attr in attrs {
        if let Some(number) = group_ref_number(&attr.0) {
            scan_immarg_group(module, number, 0, &mut immarg, &mut range);
        }
    }
    (immarg, range)
}

fn scan_immarg_text(text: &str, immarg: &mut bool, range: &mut Option<(i128, i128)>) {
    if text.trim() == "immarg" {
        *immarg = true;
    }
    if range.is_none()
        && let Some((_, lower, upper)) = range_attribute_bounds(text)
    {
        *range = Some((lower, upper));
    }
}

fn scan_immarg_group(
    module: &Module,
    number: u32,
    depth: usize,
    immarg: &mut bool,
    range: &mut Option<(i128, i128)>,
) {
    if depth > 8 {
        return;
    }
    let Some(Ok(parts)) = module.attr_group_parts(number) else {
        return;
    };
    for part in parts {
        match part.strip_prefix('#').map(str::parse) {
            Some(Ok(number)) => scan_immarg_group(module, number, depth + 1, immarg, range),
            _ => scan_immarg_text(part, immarg, range),
        }
    }
}

fn is_immediate_operand(module: &Module, operand: Operand) -> bool {
    if matches!(module.types.get(operand.ty), Type::Vector { .. }) {
        return false;
    }
    let OperandKind::Const(id) = operand.kind() else {
        return false;
    };
    matches!(
        module.constant(id).kind,
        ConstKind::Int(_) | ConstKind::Float(_) | ConstKind::Float128(_)
    )
}

fn verify_immarg_operands(
    module: &Module,
    data: &CallData,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let function = match data.callee.kind() {
        OperandKind::Function(callee) => module.functions.try_get(callee),
        _ => None,
    };
    let has_call_attrs = data.arg_attrs.iter().any(|attrs| !attrs.is_empty());
    let has_callee_attrs = function.is_some_and(|function| {
        (0..data.args.len()).any(|index| !function.param_attrs(index).is_empty())
    });
    if !has_call_attrs && !has_callee_attrs {
        return;
    }
    for (index, arg) in data.args.iter().enumerate() {
        let call_attrs = data
            .arg_attrs
            .get(index)
            .map_or(&[][..], |attrs| attrs.as_slice());
        let (call_immarg, call_range) = immarg_info(module, call_attrs, checked);
        let callee_attrs = function.map_or(&[][..], |function| function.param_attrs(index));
        let (callee_immarg, callee_range) = immarg_info(module, callee_attrs, checked);
        if call_immarg && !callee_immarg {
            errors.push(with_arg_dump(
                Error::verify(format!(
                    "immarg may not apply only to call sites in {context}"
                )),
                index,
            ));
        }
        if (call_immarg || callee_immarg) && call_range.is_some() {
            errors.push(Error::verify(format!(
                "range for immarg cannot be specified at call-site in {context}"
            )));
        }
        if (call_immarg || callee_immarg) && !is_immediate_operand(module, *arg) {
            errors.push(with_arg_dump(
                Error::verify(format!(
                    "immarg operand has non-immediate parameter in {context}"
                )),
                index,
            ));
        }
        let Some((lower, upper)) = callee_range.filter(|_| callee_immarg) else {
            continue;
        };
        let Some(value) = signed_constant_value(module, *arg) else {
            continue;
        };
        if value < lower || value >= upper {
            errors.push(Error::verify(format!(
                "immarg value {value} for arg {index} out of range [{lower},{upper}) in {context}"
            )));
        }
    }
}

fn signed_constant_value(module: &Module, operand: Operand) -> Option<i128> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    let ConstKind::Int(value) = module.constant(id).kind else {
        return None;
    };
    let bits = module.types.get(operand.ty).int_bits()?;
    if bits == 0 || bits > 128 {
        return None;
    }
    if bits == 128 {
        return Some(value as i128);
    }
    let sign = 1u128 << (bits - 1);
    if value & sign == 0 {
        Some(value as i128)
    } else {
        Some((value | !((1u128 << bits) - 1)) as i128)
    }
}

fn range_attribute_bounds(text: &str) -> Option<(u32, i128, i128)> {
    let inner = text.trim().strip_prefix("range(i")?.strip_suffix(')')?;
    let (bitwidth, bounds) = inner.split_once(' ')?;
    let (lower, upper) = bounds.split_once(',')?;
    Some((
        bitwidth.parse().ok()?,
        lower.trim().parse().ok()?,
        upper.trim().parse().ok()?,
    ))
}

fn verify_attribute_slot(
    module: &Module,
    attrs: &[Attribute],
    slot: AttrSlot,
    ty: Option<TypeId>,
    context: &str,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if attrs.is_empty() {
        return;
    }
    let group = (attrs.len() == 1)
        .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
        .flatten();
    let key = group.map(|group| (slot, ty, group));
    let expanded_key = group
        .is_none()
        .then_some((slot, ty, attrs.as_ptr() as usize, attrs.len()));
    if key.is_some_and(|key| checked.groups.contains(&key))
        || expanded_key.is_some_and(|key| checked.expanded.contains(key, expanded_slot(key)))
    {
        return;
    }
    if let Some(key) = key
        && let Some(Ok(parts)) = module.attr_group_parts(key.2)
    {
        let mut safe = true;
        for part in parts {
            if part.starts_with('#') {
                safe = false;
                break;
            }
            let name = part.split(['(', ' ', '=']).next().unwrap_or("");
            if matches!(
                name,
                "builtin"
                    | "safestack"
                    | "mustprogress"
                    | "align"
                    | "immarg"
                    | "memory"
                    | "writable"
                    | "initializes"
                    | "allocalign"
                    | "allocptr"
                    | "range"
            ) {
                safe = false;
                break;
            }
        }
        if safe {
            checked.groups.insert(key);
            return;
        }
    }
    let before = errors.len();
    let mut texts = Vec::new();
    collect_effective_attribute_texts(module, attrs, 0, &mut texts);
    let immarg_incompatible = texts.contains(&"immarg")
        && texts.iter().any(|text| {
            let name = text.split(['(', ' ', '=']).next().unwrap_or("");
            name != "immarg" && name != "range"
        });
    for text in texts {
        let name = text.split(['(', ' ', '=']).next().unwrap_or("");
        let parameter = matches!(slot, AttrSlot::Param);
        let function_slot = matches!(slot, AttrSlot::Function | AttrSlot::Call);
        match name {
            "builtin" => {
                if matches!(slot, AttrSlot::Function) {
                    errors.push(Error::verify(format!(
                        "Attribute 'builtin' can only be applied to a callsite in {context}"
                    )));
                } else if !function_slot {
                    errors.push(Error::verify(format!(
                        "'builtin' does not apply to this attribute position in {context}"
                    )));
                }
            }
            "safestack" | "mustprogress" if !matches!(slot, AttrSlot::Function) => {
                errors.push(Error::verify(format!(
                    "'{name}' is only valid on functions in {context}"
                )));
            }
            "align" if matches!(slot, AttrSlot::Call) => {
                errors.push(Error::verify(format!(
                    "'align' does not apply to calls in {context}"
                )));
            }
            "immarg" => {
                if !parameter {
                    errors.push(Error::verify(format!(
                        "'immarg' is only valid on parameters in {context}"
                    )));
                }
                if immarg_incompatible {
                    errors.push(Error::verify(format!(
                        "'immarg' is incompatible with other attributes except 'range' in {context}"
                    )));
                }
            }
            "memory" if matches!(slot, AttrSlot::Param | AttrSlot::Return) => {
                let position = if parameter {
                    "parameters"
                } else {
                    "return values"
                };
                errors.push(Error::verify(format!(
                    "'memory' does not apply to {position} in {context}"
                )));
            }
            "writable" if !parameter => errors.push(Error::verify(format!(
                "'writable' is only valid on parameters in {context}"
            ))),
            "initializes" => {
                if !parameter {
                    errors.push(Error::verify(format!(
                        "'initializes' is only valid on parameters in {context}"
                    )));
                } else if !ty.is_some_and(|ty| matches!(module.types.get(ty), Type::Pointer(_))) {
                    errors.push(Error::verify(format!(
                        "'initializes' requires a pointer parameter in {context}"
                    )));
                }
            }
            "allocalign" => {
                if !parameter {
                    errors.push(Error::verify(format!(
                        "'allocalign' is only valid on parameters in {context}"
                    )));
                } else if !ty.is_some_and(|ty| matches!(module.types.get(ty), Type::Int(_))) {
                    errors.push(Error::verify(format!(
                        "'allocalign' requires an integer parameter in {context}"
                    )));
                }
            }
            "allocptr" => {
                if !parameter {
                    errors.push(Error::verify(format!(
                        "'allocptr' is only valid on parameters in {context}"
                    )));
                } else if !ty.is_some_and(|ty| matches!(module.types.get(ty), Type::Pointer(_))) {
                    errors.push(Error::verify(format!(
                        "'allocptr' requires a pointer parameter in {context}"
                    )));
                }
            }
            "range" => {
                if function_slot {
                    errors.push(Error::verify(format!(
                        "'range' is only valid on parameters and returns in {context}"
                    )));
                } else if let Some(bitwidth) = range_attribute_bitwidth(text) {
                    let actual = ty.and_then(|ty| integer_or_vector_element_bits(module, ty));
                    if actual != Some(bitwidth) {
                        errors.push(Error::verify(format!(
                            "'range' width i{bitwidth} does not match the annotated type in {context}"
                        )));
                    }
                }
            }
            _ => {}
        }
    }
    if errors.len() == before {
        if let Some(key) = key {
            checked.groups.insert(key);
        }
        if let Some(key) = expanded_key {
            checked.expanded.insert(key, expanded_slot(key));
        }
    }
}

fn collect_effective_attribute_texts<'a>(
    module: &'a Module,
    attrs: &'a [Attribute],
    depth: usize,
    out: &mut Vec<&'a str>,
) {
    if depth > 8 {
        return;
    }
    for attr in attrs {
        if !is_group_ref(&attr.0) {
            out.push(attr.0.trim());
        }
    }
    for attr in attrs {
        if let Some(number) = group_ref_number(&attr.0) {
            collect_group_texts(module, number, depth + 1, out);
        }
    }
}

/// The texts of group `number` and of the groups it names, in the order of
/// collect_effective_attribute_texts.
fn collect_group_texts<'a>(module: &'a Module, number: u32, depth: usize, out: &mut Vec<&'a str>) {
    if depth > 8 {
        return;
    }
    let Some(Ok(parts)) = module.attr_group_parts(number) else {
        return;
    };
    // Parts are trimmed.
    out.extend(parts.clone().filter(|part| !part.starts_with('#')));
    for part in parts {
        if let Some(Ok(number)) = part.strip_prefix('#').map(str::parse) {
            collect_group_texts(module, number, depth + 1, out);
        }
    }
}
fn range_attribute_bitwidth(text: &str) -> Option<u32> {
    text.trim()
        .strip_prefix("range(i")?
        .split([' ', ','])
        .next()?
        .parse()
        .ok()
}

fn integer_or_vector_element_bits(module: &Module, ty: TypeId) -> Option<u32> {
    match module.types.get(ty) {
        Type::Int(bits) => Some(*bits),
        Type::Vector { elem, .. } => match module.types.get(*elem) {
            Type::Int(bits) => Some(*bits),
            _ => None,
        },
        _ => None,
    }
}

fn verify_attribute_set(
    module: &Module,
    attrs: &[Attribute],
    param_count: usize,
    function: &Function,
    kind: Option<&str>,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if attrs.is_empty() {
        return;
    }
    let group = (attrs.len() == 1)
        .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
        .flatten();
    let expanded_key =
        group
            .is_none()
            .then_some((attrs.as_ptr() as usize, attrs.len(), param_count));
    if group.is_some_and(|group| checked.sets.contains(&(group, param_count)))
        || expanded_key
            .is_some_and(|key| checked.expanded_sets.contains(key, expanded_set_slot(key)))
    {
        return;
    }
    let before = errors.len();
    if let Some(group) = group
        && let Some(text) = module.attr_group_text(group)
        && !text.contains("allocsize")
        && !text.contains("vscale_range")
        && !text.contains('#')
    {
        checked.sets.insert((group, param_count));
        if let Some(key) = expanded_key {
            checked.expanded_sets.insert(key, expanded_set_slot(key));
        }
        return;
    }
    let (allocsize, vscale) = if let Some(group) = group {
        if let Some(cached) = checked.group_effective.get(&group) {
            cached.clone()
        } else {
            let pair = effective_attribute_pair(module, attrs, "allocsize", "vscale_range");
            checked.group_effective.insert(group, pair.clone());
            pair
        }
    } else {
        effective_attribute_pair(module, attrs, "allocsize", "vscale_range")
    };
    if allocsize.is_none() && vscale.is_none() {
        if let Some(group) = group {
            checked.sets.insert((group, param_count));
        }
        if let Some(key) = expanded_key {
            checked.expanded_sets.insert(key, expanded_set_slot(key));
        }
        return;
    }
    let context = match kind {
        Some(kind) => format!("{kind} in @{}", module.name(function.name)),
        None => format!("@{}", module.name(function.name)),
    };
    if let Some(text) = allocsize
        && let Some((element, count)) = parse_u32_pair(&text, "allocsize")
    {
        if element as usize >= param_count {
            errors.push(Error::verify(format!(
                "'allocsize' element size argument is out of bounds in {context}"
            )));
        }
        if let Some(count) = count.filter(|value| *value != u32::MAX) {
            if count as usize >= param_count {
                errors.push(Error::verify(format!(
                    "'allocsize' number of elements argument is out of bounds in {context}"
                )));
            }
            if count == element {
                errors.push(Error::verify(format!(
                    "'allocsize' indices can't refer to the same parameter in {context}"
                )));
            }
        }
    }
    if let Some(text) = vscale
        && let Some((min, max)) = parse_u32_pair(&text, "vscale_range")
    {
        let max = max.unwrap_or(min);
        if min == 0 && max != 0 {
            errors.push(Error::verify(format!(
                "'vscale_range' minimum must be greater than 0 in {context}"
            )));
        } else if min != 0 && !min.is_power_of_two() {
            errors.push(Error::verify(format!(
                "'vscale_range' minimum must be power-of-two value in {context}"
            )));
        }
        if max != 0 {
            if !max.is_power_of_two() {
                errors.push(Error::verify(format!(
                    "'vscale_range' maximum must be power-of-two value in {context}"
                )));
            }
            if min > max {
                errors.push(Error::verify(format!(
                    "'vscale_range' minimum cannot be greater than maximum in {context}"
                )));
            }
        }
    }
    if errors.len() == before {
        if let Some(group) = group {
            checked.sets.insert((group, param_count));
        }
        if let Some(key) = expanded_key {
            checked.expanded_sets.insert(key, expanded_set_slot(key));
        }
    }
}

fn effective_attribute_pair(
    module: &Module,
    attrs: &[Attribute],
    first_name: &str,
    second_name: &str,
) -> (Option<String>, Option<String>) {
    let mut first = None;
    let mut second = None;
    collect_effective_attribute_pair(
        module,
        attrs,
        first_name,
        second_name,
        0,
        &mut first,
        &mut second,
    );
    (first, second)
}

fn collect_effective_attribute_pair(
    module: &Module,
    attrs: &[Attribute],
    first_name: &str,
    second_name: &str,
    depth: usize,
    first: &mut Option<String>,
    second: &mut Option<String>,
) {
    if depth > 8 {
        return;
    }
    for attr in attrs {
        if !is_group_ref(&attr.0) {
            apply_effective_attribute_pair(&attr.0, first_name, second_name, first, second);
        }
    }
    for attr in attrs {
        if let Some(number) = group_ref_number(&attr.0) {
            expand_effective_group_pair(
                module,
                number,
                first_name,
                second_name,
                depth + 1,
                first,
                second,
            );
        }
    }
}

fn expand_effective_group_pair(
    module: &Module,
    number: u32,
    first_name: &str,
    second_name: &str,
    depth: usize,
    first: &mut Option<String>,
    second: &mut Option<String>,
) {
    if depth > 8 {
        return;
    }
    let Some(Ok(parts)) = module.attr_group_parts(number) else {
        return;
    };
    for part in parts {
        match part.strip_prefix('#') {
            None => {
                apply_trimmed_effective_attribute_pair(part, first_name, second_name, first, second)
            }
            Some(number) => {
                if let Ok(number) = number.parse() {
                    expand_effective_group_pair(
                        module,
                        number,
                        first_name,
                        second_name,
                        depth + 1,
                        first,
                        second,
                    );
                }
            }
        }
    }
}

fn apply_effective_attribute_pair(
    text: &str,
    first_name: &str,
    second_name: &str,
    first: &mut Option<String>,
    second: &mut Option<String>,
) {
    apply_trimmed_effective_attribute_pair(text.trim(), first_name, second_name, first, second);
}

fn apply_trimmed_effective_attribute_pair(
    text: &str,
    first_name: &str,
    second_name: &str,
    first: &mut Option<String>,
    second: &mut Option<String>,
) {
    for (name, current) in [(first_name, first), (second_name, second)] {
        let Some(rest) = text.strip_prefix(name) else {
            continue;
        };
        if !rest.starts_with('(') {
            continue;
        }
        if name == "vscale_range" && is_absent_vscale_range(text) {
            continue;
        }
        *current = Some(text.to_string());
    }
}

fn effective_attribute(module: &Module, attrs: &[Attribute], name: &str) -> Option<String> {
    let mut current = None;
    collect_effective_attribute(module, attrs, name, 0, &mut current);
    current
}

fn collect_effective_attribute(
    module: &Module,
    attrs: &[Attribute],
    name: &str,
    depth: usize,
    current: &mut Option<String>,
) {
    if depth > 8 {
        return;
    }
    for attr in attrs {
        if !is_group_ref(&attr.0) {
            apply_effective_attribute(&attr.0, name, current);
        }
    }
    for attr in attrs {
        if let Some(number) = group_ref_number(&attr.0) {
            expand_effective_group(module, number, name, depth + 1, current);
        }
    }
}
fn expand_effective_group(
    module: &Module,
    number: u32,
    name: &str,
    depth: usize,
    current: &mut Option<String>,
) {
    if depth > 8 {
        return;
    }
    let Some(Ok(parts)) = module.attr_group_parts(number) else {
        return;
    };
    // Parts are trimmed; most are not references.
    for part in parts {
        match part.strip_prefix('#') {
            None => apply_trimmed_effective_attribute(part, name, current),
            Some(number) => {
                if let Ok(number) = number.parse() {
                    expand_effective_group(module, number, name, depth + 1, current);
                }
            }
        }
    }
}
fn is_group_ref(text: &str) -> bool {
    text.trim_start().starts_with('#')
}

fn group_ref_number(text: &str) -> Option<u32> {
    text.trim().strip_prefix('#')?.parse().ok()
}
fn apply_effective_attribute(text: &str, name: &str, current: &mut Option<String>) {
    apply_trimmed_effective_attribute(text.trim(), name, current);
}

fn apply_trimmed_effective_attribute(text: &str, name: &str, current: &mut Option<String>) {
    let Some(rest) = text.strip_prefix(name) else {
        return;
    };
    if !rest.starts_with('(') {
        return;
    }
    if name == "vscale_range" && is_absent_vscale_range(text) {
        return;
    }
    *current = Some(text.to_string());
}

fn verify_function(
    module: &Module,
    func_id: FuncId,
    function: &Function,
    ret: crate::ty::TypeId,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    for (index, local) in function.locals.iter().enumerate() {
        if !local.is_param() && local.def().is_none() {
            let name = local
                .name()
                .map(|name| module.name(name).to_string())
                .unwrap_or_else(|| index.to_string());
            errors.push(Error::verify(format!(
                "use of undefined local value %{name}"
            )));
        }
    }
    if !function.is_declaration
        && function.personality().is_none()
        && function.insts.iter().any(|(_, inst)| {
            matches!(
                inst.kind,
                InstKind::LandingPad { .. }
                    | InstKind::CatchSwitch { .. }
                    | InstKind::CatchPad { .. }
                    | InstKind::CleanupPad { .. }
                    | InstKind::CatchRet { .. }
                    | InstKind::CleanupRet { .. }
            )
        })
    {
        errors.push(Error::verify(format!(
            "function @{} with exception-handling instructions requires a personality",
            module.name(function.name)
        )));
    }
    let mut predecessors = collect_predecessors(function);
    for list in &mut predecessors {
        list.sort_unstable();
    }
    let mut equivalent_constants = FastHashMap::default();
    let mut zero_constants = FastHashMap::default();
    for (block_id, block) in function.blocks.iter() {
        if block.insts.is_empty() {
            let label = block.name().map(|name| module.name(name)).unwrap_or("0");
            errors.push(Error::verify(format!(
                "block %{label} in @{} has no terminator",
                module.name(function.name)
            )));
            continue;
        }
        let mut saw_non_phi = false;
        let mut saw_eh_pad = false;
        for (index, &inst_id) in block.insts.iter().enumerate() {
            let inst = &function.insts[inst_id];
            let is_last = index + 1 == block.insts.len();
            let is_phi = matches!(inst.kind, InstKind::Phi { .. });
            let is_eh_pad = matches!(
                inst.kind,
                InstKind::LandingPad { .. }
                    | InstKind::CatchPad { .. }
                    | InstKind::CleanupPad { .. }
                    | InstKind::CatchSwitch { .. }
            );
            if is_phi {
                if saw_non_phi {
                    errors.push(Error::verify("PHI nodes not grouped at top of basic block"));
                }
            } else {
                if is_eh_pad {
                    if function.entry() == Some(block_id) {
                        errors.push(Error::verify("EH pad cannot be in entry block"));
                    }
                    if saw_non_phi {
                        errors.push(Error::verify(
                            "EH pad is not the first non-PHI instruction in the block",
                        ));
                    }
                    if saw_eh_pad {
                        errors.push(Error::verify("multiple EH pads in one block"));
                    }
                    saw_eh_pad = true;
                }
                saw_non_phi = true;
            }
            if !is_last && inst.kind.is_terminator() {
                errors.push(Error::verify(format!(
                    "instruction after terminator in @{}",
                    module.name(function.name)
                )));
            }
            if is_last && !inst.kind.is_terminator() {
                errors.push(Error::verify(format!(
                    "block in @{} does not end with a terminator",
                    module.name(function.name)
                )));
            }
            if let Some(result) = function.inst_result(inst_id) {
                if result as usize >= function.locals.len() {
                    errors.push(malformed(format!(
                        "instruction result in @{} is out of range",
                        module.name(function.name)
                    )));
                } else if function.local(result).def() != Some(inst_id) {
                    errors.push(malformed(format!(
                        "instruction result in @{} does not point back to the instruction",
                        module.name(function.name)
                    )));
                }
            }
            let before = errors.len();
            verify_instruction(
                module,
                function,
                inst_id,
                inst,
                function.inst_result(inst_id),
                ret,
                checked,
                errors,
            );
            limit_instruction_errors(errors, before, &inst.kind);
            for error in &mut errors[before..] {
                mark_instruction_dump(error, func_id, function, inst_id);
            }
            if let InstKind::Phi { incoming, .. } = &inst.kind {
                verify_phi_predecessors(
                    module,
                    block_id,
                    incoming,
                    &predecessors,
                    &mut equivalent_constants,
                    &mut zero_constants,
                    errors,
                );
            }
        }
    }
}

fn collect_predecessors(function: &Function) -> Vec<Vec<crate::function::BlockId>> {
    let mut predecessors = vec![Vec::new(); function.blocks.len()];
    for (source, block) in function.blocks.iter() {
        let Some(inst_id) = block.insts.last().copied() else {
            continue;
        };
        let mut add = |dest: crate::function::BlockId| {
            if let Some(list) = predecessors.get_mut(dest.index()) {
                list.push(source);
            }
        };
        match &function.insts[inst_id].kind {
            InstKind::Br { dest } => add(*dest),
            InstKind::CondBr {
                then_block,
                else_block,
                ..
            } => {
                add(*then_block);
                add(*else_block);
            }
            InstKind::Switch { default, cases, .. } => {
                add(*default);
                for (_, dest) in cases.iter() {
                    add(*dest);
                }
            }
            InstKind::IndirectBr { destinations, .. } => {
                for dest in destinations.iter() {
                    add(*dest);
                }
            }
            InstKind::Invoke {
                normal_dest,
                unwind_dest,
                ..
            } => {
                add(*normal_dest);
                add(*unwind_dest);
            }
            InstKind::CallBr {
                default_dest,
                indirect_dests,
                ..
            } => {
                add(*default_dest);
                for dest in indirect_dests.iter() {
                    add(*dest);
                }
            }
            InstKind::CatchSwitch { data } => {
                for dest in data.handlers.iter() {
                    add(*dest);
                }
                if let Some(dest) = data.unwind_dest {
                    add(dest);
                }
            }
            InstKind::CatchRet { successor, .. } => add(*successor),
            InstKind::CleanupRet {
                unwind_dest: Some(dest),
                ..
            } => add(*dest),
            _ => {}
        }
    }
    predecessors
}

fn verify_phi_predecessors(
    module: &Module,
    block: crate::function::BlockId,
    incoming: &[(Operand, crate::function::BlockId)],
    predecessors: &[Vec<crate::function::BlockId>],
    equivalent_constants: &mut FastHashMap<
        (crate::constant::ConstId, crate::constant::ConstId),
        bool,
    >,
    zero_constants: &mut FastHashMap<crate::constant::ConstId, bool>,
    errors: &mut Vec<VerifyError>,
) {
    let Some(expected) = predecessors.get(block.index()) else {
        return;
    };
    let mut values: Vec<_> = incoming
        .iter()
        .map(|(value, block)| (*block, *value))
        .collect();
    values.sort_unstable_by_key(|(block, _)| *block);

    let mut mismatch = values.len() != expected.len();
    let mut conflicting = false;
    for (index, (block, value)) in values.iter().enumerate() {
        if expected.get(index) != Some(block) {
            mismatch = true;
        }
        if index > 0 {
            let (previous_block, previous_value) = values[index - 1];
            if previous_block == *block
                && !operands_equivalent(
                    module,
                    previous_value,
                    *value,
                    equivalent_constants,
                    zero_constants,
                )
            {
                conflicting = true;
            }
        }
    }
    if conflicting {
        errors.push(Error::verify(
            "PHI node has multiple entries for the same basic block with different incoming values",
        ));
    }
    if mismatch {
        errors.push(Error::verify("PHI node entries do not match predecessors"));
    }
}

fn operands_equivalent(
    module: &Module,
    lhs: Operand,
    rhs: Operand,
    equivalent_constants: &mut FastHashMap<
        (crate::constant::ConstId, crate::constant::ConstId),
        bool,
    >,
    zero_constants: &mut FastHashMap<crate::constant::ConstId, bool>,
) -> bool {
    if lhs == rhs {
        return true;
    }
    let (OperandKind::Const(lhs), OperandKind::Const(rhs)) = (lhs.kind(), rhs.kind()) else {
        return false;
    };
    constants_equivalent(module, lhs, rhs, equivalent_constants, zero_constants)
}

fn constants_equivalent(
    module: &Module,
    lhs: crate::constant::ConstId,
    rhs: crate::constant::ConstId,
    equivalent_constants: &mut FastHashMap<
        (crate::constant::ConstId, crate::constant::ConstId),
        bool,
    >,
    zero_constants: &mut FastHashMap<crate::constant::ConstId, bool>,
) -> bool {
    if lhs == rhs {
        return true;
    }
    let key = (lhs, rhs);
    if let Some(&result) = equivalent_constants.get(&key) {
        return result;
    }
    // A cyclic aggregate would otherwise recurse forever; it is not equal to
    // anything it contains, so a false placeholder is the safe answer.
    equivalent_constants.insert(key, false);
    let lhs_constant = module.constant(lhs);
    let rhs_constant = module.constant(rhs);
    let result = lhs_constant.ty == rhs_constant.ty
        && (lhs_constant == rhs_constant
            || (constant_is_zero(module, lhs, zero_constants)
                && constant_is_zero(module, rhs, zero_constants))
            || match (&lhs_constant.kind, &rhs_constant.kind) {
                (ConstKind::String(lhs), ConstKind::String(rhs)) => lhs == rhs,
                (ConstKind::String(bytes), ConstKind::Aggregate(elements))
                | (ConstKind::Aggregate(elements), ConstKind::String(bytes)) => {
                    elements.len() == bytes.len()
                        && elements.iter().zip(bytes).all(|(element, byte)| {
                            match module.constant(*element).kind {
                                ConstKind::Int(value) => value == u128::from(*byte),
                                ConstKind::ZeroInitializer => *byte == 0,
                                _ => false,
                            }
                        })
                }
                (ConstKind::Aggregate(lhs), ConstKind::Aggregate(rhs)) => {
                    lhs.len() == rhs.len()
                        && lhs.iter().zip(rhs).all(|(lhs, rhs)| {
                            constants_equivalent(
                                module,
                                *lhs,
                                *rhs,
                                equivalent_constants,
                                zero_constants,
                            )
                        })
                }
                _ => false,
            });
    equivalent_constants.insert(key, result);
    result
}

fn constant_is_zero(
    module: &Module,
    id: crate::constant::ConstId,
    zero_constants: &mut FastHashMap<crate::constant::ConstId, bool>,
) -> bool {
    if let Some(&result) = zero_constants.get(&id) {
        return result;
    }
    zero_constants.insert(id, false);
    let result = match &module.constant(id).kind {
        ConstKind::Int(value) => *value == 0,
        ConstKind::Float(bits) => *bits == 0,
        ConstKind::Float128(bits) => *bits == 0,
        ConstKind::Null | ConstKind::ZeroInitializer => true,
        ConstKind::String(bytes) => bytes.iter().all(|byte| *byte == 0),
        ConstKind::Aggregate(elements) => elements
            .iter()
            .all(|element| constant_is_zero(module, *element, zero_constants)),
        _ => false,
    };
    zero_constants.insert(id, result);
    result
}

/// The value of a switch case, or `None` when it is not a constant integer.
pub(crate) fn switch_case_key(module: &Module, case: crate::constant::ConstId) -> Option<u128> {
    match module.constant(case).kind {
        ConstKind::Int(value) => Some(value),
        ConstKind::ZeroInitializer => Some(0),
        _ => None,
    }
}

/// `Verifier::verifyInlineAsmCall`, for calls, invokes and callbrs whose
/// callee is inline asm, with the `unwind` check of `visitCallBrInst`. Like
/// C++'s `Check`, it reports the first failure of a call and stops.
fn verify_inline_asm_call(
    module: &Module,
    function: &Function,
    inst_id: InstId,
    inst: &Instruction,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let data = match &inst.kind {
        InstKind::Call { data, .. }
        | InstKind::CallBr { data, .. }
        | InstKind::Invoke { data, .. } => data,
        _ => return,
    };
    let OperandKind::Const(callee) = data.callee.kind() else {
        return;
    };
    let Some(ConstKind::InlineAsm(asm)) = module
        .constants
        .try_get(callee)
        .map(|constant| &constant.kind)
    else {
        return;
    };
    if asm.unwind && matches!(inst.kind, InstKind::CallBr { .. }) {
        errors.push(without_dump(Error::verify(
            "Unwinding from Callbr is not allowed",
        )));
        return;
    }
    let mut fail = |message: &str| errors.push(Error::verify(message));
    let mut arg_no = 0;
    let mut labels = 0;
    for constraint in parse_constraints(&asm.constraints) {
        if constraint.kind == ConstraintKind::Label {
            labels += 1;
            continue;
        }
        if !constraint.has_arg() {
            continue;
        }
        // The parser checks the constraints against the arguments; bitcode
        // is not checked, and C++ then reads past the arguments
        // (divergence D-0008).
        let Some(arg) = data.args.get(arg_no) else {
            break;
        };
        let element_type = data.arg_attrs.get(arg_no).is_some_and(|attrs| {
            checked
                .element_type
                .get_or_insert_with(attr_identity(attrs), || {
                    let mut texts = Vec::new();
                    collect_effective_attribute_texts(module, attrs, 0, &mut texts);
                    texts
                        .iter()
                        .any(|text| text.split(['(', ' ', '=']).next() == Some("elementtype"))
                })
        });
        if constraint.is_indirect {
            if !module.types.is_valid(arg.ty)
                || !matches!(module.types.get(arg.ty), Type::Pointer(_))
            {
                return fail("Operand for indirect constraint must have pointer type");
            }
            if !element_type {
                return fail("Operand for indirect constraint must have elementtype attribute");
            }
        } else if element_type {
            return fail("Elementtype attribute can only be applied for indirect constraints");
        }
        arg_no += 1;
    }
    if let InstKind::CallBr { indirect_dests, .. } = &inst.kind {
        if labels != indirect_dests.len() {
            return fail("Number of label constraints does not match number of callbr dests");
        }
    } else if labels != 0 {
        return fail("Label constraints can only be used with callbr");
    }
    if function
        .inst_metadata
        .metadata_other_than_dbg(inst_id)
        .iter()
        .any(|attachment| attachment.kind == "callees")
    {
        fail("!callees metadata is not allowed on inline asm calls");
    }
}

fn verify_instruction(
    module: &Module,
    function: &Function,
    inst_id: InstId,
    inst: &Instruction,
    result: Option<LocalId>,
    ret: crate::ty::TypeId,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    let result_ty = result.and_then(|local| {
        function
            .locals
            .get(local as usize)
            .map(|_| function.local_type(local))
    });
    verify_inline_asm_call(module, function, inst_id, inst, checked, errors);
    match &inst.kind {
        InstKind::Binary { lhs, rhs, .. } => {
            check_operand(module, function, *lhs, errors, "operand");
            check_operand(module, function, *rhs, errors, "operand");
        }
        InstKind::ICmp { lhs, rhs, .. } => {
            check_operand(module, function, *lhs, errors, "operand");
            check_operand(module, function, *rhs, errors, "operand");
            if let Some(result_ty) = result_ty
                && !comparison_result_ok(module, lhs.ty, result_ty)
            {
                errors.push(Error::verify(
                    "icmp result type does not match the operand vector",
                ));
            }
        }
        InstKind::FCmp { lhs, rhs, .. } => {
            check_operand(module, function, *lhs, errors, "operand");
            check_operand(module, function, *rhs, errors, "operand");
            if let Some(result_ty) = result_ty
                && !comparison_result_ok(module, lhs.ty, result_ty)
            {
                errors.push(Error::verify(
                    "fcmp result type does not match the operand vector",
                ));
            }
        }
        InstKind::FNeg { value, .. } => {
            check_operand(module, function, *value, errors, "operand");
        }
        InstKind::Alloca {
            elem_ty,
            count,
            swifterror,
            ..
        } => {
            if *elem_ty as usize >= module.types.len() {
                errors.push(malformed("alloca element type is out of range"));
            } else {
                // Verifier::visitAllocaInst; the parser only checks the size
                // of an alloca without an alignment.
                if !module.is_sized_type(*elem_ty) {
                    errors.push(Error::verify("Cannot allocate unsized type"));
                }
                if let Some(count) = count
                    && !matches!(module.types.get(count.ty), Type::Int(_))
                {
                    errors.push(Error::verify("Alloca array size must have integer type"));
                }
                if *swifterror {
                    if !matches!(module.types.get(*elem_ty), Type::Pointer(_)) {
                        errors.push(Error::verify("swifterror alloca must have pointer type"));
                    }
                    // AllocaInst::isArrayAllocation: a count that is not
                    // the constant 1.
                    let array = count.is_some_and(|count| match count.kind() {
                        OperandKind::Const(id) => {
                            !matches!(module.constant(id).kind, ConstKind::Int(1))
                        }
                        _ => true,
                    });
                    if array {
                        errors.push(Error::verify(
                            "swifterror alloca must not be array allocation",
                        ));
                    }
                }
            }
            if let Some(count) = count {
                check_operand(module, function, *count, errors, "alloca count");
            }
        }
        InstKind::Load {
            ty,
            ptr,
            align,
            ordering,
            ..
        } => {
            check_operand(module, function, *ptr, errors, "load pointer");
            if ordering.is_atomic() {
                if align.is_none() {
                    errors.push(Error::verify("atomic load requires an explicit alignment"));
                }
                if !ordering.is_load_valid() {
                    errors.push(Error::verify("invalid atomic load ordering"));
                }
                if !atomic_memory_type_ok(module, *ty) || !atomic_operand_size_ok(module, *ty) {
                    errors.push(Error::verify(
                        "atomic load operand must have a power-of-two size and integer, pointer, floating point, or vector type",
                    ));
                }
            }
        }
        InstKind::Store {
            value,
            ptr,
            align,
            ordering,
            ..
        } => {
            check_operand(module, function, *value, errors, "store value");
            check_operand(module, function, *ptr, errors, "store pointer");
            if ordering.is_atomic() {
                if align.is_none() {
                    errors.push(Error::verify("atomic store requires an explicit alignment"));
                }
                if !ordering.is_store_valid() {
                    errors.push(Error::verify("invalid atomic store ordering"));
                }
                if !atomic_memory_type_ok(module, value.ty)
                    || !atomic_operand_size_ok(module, value.ty)
                {
                    errors.push(Error::verify(
                        "atomic store operand must have a power-of-two size and integer, pointer, floating point, or vector type",
                    ));
                }
            }
        }
        InstKind::AtomicRmw {
            op,
            elementwise,
            ptr,
            value,
            ordering,
            ..
        } => {
            check_operand(module, function, *ptr, errors, "atomicrmw pointer");
            check_operand(module, function, *value, errors, "atomicrmw value");
            if !ordering.is_rmw_valid() {
                errors.push(Error::verify("invalid atomicrmw ordering"));
            }
            if *elementwise && !matches!(module.types.get(value.ty), Type::Vector { .. }) {
                errors.push(Error::verify(
                    "elementwise atomicrmw requires a vector operand",
                ));
            }
            if *elementwise && *ordering == AtomicOrdering::SequentiallyConsistent {
                errors.push(Error::verify(
                    "atomicrmw elementwise cannot be sequentially consistent",
                ));
            }
            let value_is_float = match module.types.get(value.ty) {
                Type::Float(_) => true,
                Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Float(_)),
                _ => false,
            };
            if *op != AtomicRmwOp::Xchg && op.is_float() != value_is_float {
                errors.push(Error::verify(
                    "atomicrmw operation does not match the value type",
                ));
            }
            if !atomic_rmw_type_ok(module, *op, value.ty) {
                errors.push(Error::verify(
                    "atomicrmw operand type is not supported by the operation",
                ));
            } else if !atomic_operand_size_ok(module, value.ty) {
                errors.push(Error::verify(
                    "atomicrmw operand size must be a power-of-two byte-sized value",
                ));
            }
            match result_ty {
                Some(result_ty) if result_ty == value.ty => {}
                Some(_) => errors.push(Error::verify(
                    "atomicrmw result type does not match the value type",
                )),
                None => errors.push(Error::verify("atomicrmw requires a result")),
            }
        }
        InstKind::CmpXchg { data } => {
            let CmpXchgData {
                ptr,
                cmp,
                new,
                align,
                success,
                failure,
                ..
            } = &**data;
            check_operand(module, function, *ptr, errors, "cmpxchg pointer");
            check_operand(module, function, *cmp, errors, "cmpxchg compare value");
            check_operand(module, function, *new, errors, "cmpxchg new value");
            if align.is_none() {
                errors.push(Error::verify("cmpxchg requires an explicit alignment"));
            }
            if !success.is_cmpxchg_success_valid() {
                errors.push(Error::verify("invalid cmpxchg success ordering"));
            }
            if !failure.is_cmpxchg_failure_valid() {
                errors.push(Error::verify("invalid cmpxchg failure ordering"));
            }
            if cmp.ty != new.ty {
                errors.push(Error::verify(
                    "cmpxchg compare and new values have different types",
                ));
            }
            if !cmpxchg_type_ok(module, cmp.ty) {
                errors.push(Error::verify(
                    "cmpxchg operand must have integer or pointer type",
                ));
            } else if !atomic_operand_size_ok(module, cmp.ty) {
                errors.push(Error::verify(
                    "cmpxchg operand size must be a power-of-two byte-sized value",
                ));
            }
            let result_ok =
                result_ty.is_some_and(|result_ty| match module.types.struct_body(result_ty) {
                    Some((fields, false)) if fields.len() == 2 => {
                        fields[0] == cmp.ty && matches!(module.types.get(fields[1]), Type::Int(1))
                    }
                    _ => false,
                });
            if !result_ok {
                errors.push(Error::verify("cmpxchg result type must be { value, i1 }"));
            }
        }
        InstKind::Gep {
            source_ty,
            ptr,
            indices,
            ..
        } => {
            check_operand(module, function, *ptr, errors, "getelementptr pointer");
            for index in indices {
                check_operand(module, function, index.value, errors, "getelementptr index");
            }
            verify_gep(module, result_ty, *source_ty, ptr.ty, indices, errors);
        }
        InstKind::Call { data, .. } => {
            let CallData {
                callee,
                args,
                operand_bundles,
                ..
            } = &**data;
            check_operand(module, function, *callee, errors, "call callee");
            check_callee_pointer(module, *callee, errors, "call callee");
            for arg in args {
                check_operand(module, function, *arg, errors, "call argument");
            }
            verify_attribute_set(
                module,
                &data.attrs,
                args.len(),
                function,
                Some("a call"),
                checked,
                errors,
            );
            if verify_call_signature(module, data, result_ty, errors) {
                verify_call_attributes(module, data, "a call", checked, errors);
            }
            for bundle in operand_bundles {
                for input in &bundle.inputs {
                    check_operand(
                        module,
                        function,
                        *input,
                        errors,
                        "call operand bundle input",
                    );
                }
            }
            verify_masked_memory_alignment(module, data, errors);
            verify_is_fpclass_mask(module, data, errors);
        }
        InstKind::CallBr {
            data,
            default_dest,
            indirect_dests,
        } => {
            let CallData {
                callee,
                args,
                operand_bundles,
                ..
            } = &**data;
            check_operand(module, function, *callee, errors, "callbr callee");
            check_callee_pointer(module, *callee, errors, "callbr callee");
            for arg in args {
                check_operand(module, function, *arg, errors, "callbr argument");
            }
            // visitCallBrInst does not call visitCallBase, so C++ checks no
            // attribute of a callbr.
            verify_call_signature(module, data, result_ty, errors);
            for bundle in operand_bundles {
                for input in &bundle.inputs {
                    check_operand(
                        module,
                        function,
                        *input,
                        errors,
                        "callbr operand bundle input",
                    );
                }
            }
            check_block(
                function,
                *default_dest,
                errors,
                "callbr default destination",
            );
            for destination in indirect_dests {
                check_block(
                    function,
                    *destination,
                    errors,
                    "callbr indirect destination",
                );
            }
            let supported_intrinsic = match callee.kind() {
                OperandKind::Function(id) => module
                    .functions
                    .try_get(id)
                    .is_some_and(|function| module.name(function.name) == "llvm.amdgcn.kill"),
                _ => false,
            };
            match callee.kind() {
                OperandKind::Const(id)
                    if module.constants.try_get(id).is_some_and(|constant| {
                        matches!(constant.kind, ConstKind::InlineAsm { .. })
                    }) => {}
                _ if supported_intrinsic => {}
                _ => errors.push(Error::verify("callbr callee is not inline asm")),
            }
            for arg in args {
                let OperandKind::Const(id) = arg.kind() else {
                    continue;
                };
                let Some(ConstKind::BlockAddress {
                    function: target_function,
                    block,
                }) = module.constants.try_get(id).map(|constant| &constant.kind)
                else {
                    continue;
                };
                let Some(target) = module.functions.try_get(*target_function) else {
                    errors.push(Error::verify(
                        "callbr label argument targets an unknown function",
                    ));
                    continue;
                };
                if target.name != function.name {
                    errors.push(Error::verify(
                        "callbr label argument targets another function",
                    ));
                    continue;
                }
                if function.blocks.try_get(*block).is_none() {
                    errors.push(malformed("callbr label argument targets an unknown block"));
                }
            }
        }
        InstKind::Invoke {
            data,
            normal_dest,
            unwind_dest,
        } => {
            let CallData {
                callee,
                args,
                operand_bundles,
                ..
            } = &**data;
            check_operand(module, function, *callee, errors, "invoke callee");
            check_callee_pointer(module, *callee, errors, "invoke callee");
            for arg in args {
                check_operand(module, function, *arg, errors, "invoke argument");
            }
            if verify_call_signature(module, data, result_ty, errors) {
                verify_call_attributes(module, data, "an invoke", checked, errors);
                verify_is_fpclass_mask(module, data, errors);
                if let OperandKind::Function(id) = callee.kind()
                    && let Some(target) = module.functions.try_get(id)
                    && !invokable_intrinsic(module.name(target.name))
                {
                    errors.push(Error::verify(
                        "Cannot invoke an intrinsic other than donothing, patchpoint, \
                         statepoint, coro_resume, coro_destroy, clang.arc.attachedcall, \
                         wasm.(re)throw or bpf.unwind.exit",
                    ));
                }
            }
            for bundle in operand_bundles {
                for input in &bundle.inputs {
                    check_operand(
                        module,
                        function,
                        *input,
                        errors,
                        "invoke operand bundle input",
                    );
                }
            }
            check_block(function, *normal_dest, errors, "invoke normal destination");
            check_block(function, *unwind_dest, errors, "invoke unwind destination");
            if let OperandKind::Function(id) = callee.kind()
                && let Some(function_ref) = module.functions.try_get(id)
                && module.name(function_ref.name).starts_with("llvm.")
                && module.types.is_valid(function_ref.ty)
                && let Some((_, params, varargs)) = module.function_type(id)
                && !varargs
                && params.len() != args.len()
            {
                errors.push(Error::verify(format!(
                    "invoke of @{} has the wrong number of arguments",
                    module.name(function_ref.name)
                )));
            }
        }
        InstKind::LandingPad { ty, clauses, .. } => {
            if result_ty != Some(*ty) {
                errors.push(Error::verify(
                    "landingpad result type does not match its declared type",
                ));
            }
            for (clause, value) in clauses {
                check_operand(module, function, *value, errors, "landingpad clause");
                match clause {
                    LandingPadClause::Catch
                        if !matches!(module.types.get(value.ty), Type::Pointer(_)) =>
                    {
                        errors.push(Error::verify("landingpad catch clause is not a pointer"));
                    }
                    LandingPadClause::Filter
                        if !matches!(module.types.get(value.ty), Type::Array { .. }) =>
                    {
                        errors.push(Error::verify("landingpad filter clause is not an array"));
                    }
                    _ => {}
                }
            }
        }
        InstKind::Resume { value } => {
            check_operand(module, function, *value, errors, "resume value");
        }
        InstKind::CatchSwitch { data } => {
            let parent_pad = &data.parent_pad;
            let handlers = &data.handlers;
            let unwind_dest = &data.unwind_dest;
            if let Some(parent_pad) = parent_pad {
                check_token_operand(
                    module,
                    function,
                    *parent_pad,
                    errors,
                    "catchswitch parent pad",
                );
            }
            if handlers.is_empty() {
                errors.push(Error::verify("catchswitch has no handlers"));
            }
            for handler in handlers {
                check_block(function, *handler, errors, "catchswitch handler");
            }
            if let Some(unwind_dest) = unwind_dest {
                check_block(
                    function,
                    *unwind_dest,
                    errors,
                    "catchswitch unwind destination",
                );
            }
            if let Some(result_ty) = result_ty
                && !matches!(module.types.get(result_ty), Type::Token)
            {
                errors.push(Error::verify("catchswitch result type is not token"));
            }
        }
        InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
            if let Some(parent_pad) = parent_pad {
                check_token_operand(module, function, *parent_pad, errors, "funclet parent pad");
            }
            for arg in args {
                check_operand(module, function, *arg, errors, "funclet pad argument");
            }
            if let Some(result_ty) = result_ty
                && !matches!(module.types.get(result_ty), Type::Token)
            {
                errors.push(Error::verify("funclet pad result type is not token"));
            }
        }
        InstKind::CatchRet {
            catch_pad,
            successor,
        } => {
            check_token_operand(module, function, *catch_pad, errors, "catchret operand");
            check_block(function, *successor, errors, "catchret successor");
        }
        InstKind::CleanupRet {
            cleanup_pad,
            unwind_dest,
        } => {
            check_token_operand(module, function, *cleanup_pad, errors, "cleanupret operand");
            if let Some(unwind_dest) = unwind_dest {
                check_block(
                    function,
                    *unwind_dest,
                    errors,
                    "cleanupret unwind destination",
                );
            }
        }
        InstKind::Phi { incoming, .. } => {
            if let Some(ty) = result_ty
                && !is_first_class_type(module, ty)
            {
                errors.push(Error::verify("phi node must have first class type"));
            }
            let expected = result.map(|local| function.local_type(local));
            for (value, block) in incoming {
                check_operand(module, function, *value, errors, "phi value");
                check_block(function, *block, errors, "phi predecessor");
                if let Some(expected) = expected
                    && value.ty != expected
                {
                    errors.push(Error::verify(
                        "phi value type does not match the result type",
                    ));
                }
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            fastmath,
        } => {
            check_operand(module, function, *cond, errors, "select condition");
            check_operand(module, function, *on_true, errors, "select value");
            check_operand(module, function, *on_false, errors, "select value");
            if !is_i1_or_vector_i1(module, cond.ty) {
                errors.push(Error::verify(
                    "select condition is not i1 or a vector of i1",
                ));
            }
            if on_true.ty != on_false.ty {
                errors.push(Error::verify("both values to select must have same type"));
            }
            if result_ty != Some(on_true.ty) {
                errors.push(Error::verify(
                    "select result type does not match the selected values",
                ));
            }
            if !fastmath.is_empty() && !result_ty.is_some_and(|ty| is_fp_select_type(module, ty)) {
                errors.push(Error::verify(
                    "fast-math-flags specified for select without floating-point scalar or vector return type",
                ));
            }
        }
        InstKind::Cast { op, value, to, .. } => {
            check_operand(module, function, *value, errors, "cast value");
            if *to as usize >= module.types.len() {
                errors.push(malformed("cast target type is out of range"));
            } else {
                if result_ty != Some(*to) {
                    errors.push(Error::verify("cast result type does not match its target"));
                }
                verify_cast(module, value.ty, *to, *op, errors);
            }
        }
        InstKind::Ret { value } => match value {
            Some(value) => {
                check_operand(module, function, *value, errors, "return value");
                if value.ty != ret {
                    errors.push(Error::verify(format!(
                        "return type does not match in @{}",
                        module.name(function.name)
                    )));
                }
            }
            None => {
                if !module.types.get(ret).is_void() {
                    errors.push(Error::verify(format!(
                        "missing return value in @{}",
                        module.name(function.name)
                    )));
                }
            }
        },
        InstKind::Br { dest } => check_block(function, *dest, errors, "branch target"),
        InstKind::CondBr {
            cond,
            then_block,
            else_block,
        } => {
            check_operand(module, function, *cond, errors, "branch condition");
            if !matches!(module.types.get(cond.ty), Type::Int(1)) {
                errors.push(Error::verify("conditional branch condition is not i1"));
            }
            check_block(function, *then_block, errors, "branch target");
            check_block(function, *else_block, errors, "branch target");
        }
        InstKind::Switch {
            value,
            default,
            cases,
        } => {
            check_operand(module, function, *value, errors, "switch value");
            check_block(function, *default, errors, "switch default");
            let mut seen_ints = HashSet::with_capacity(cases.len());
            let mut seen_ids = HashSet::with_capacity(cases.len());
            for (case, block) in cases {
                let duplicate = match switch_case_key(module, *case) {
                    Some(key) => !seen_ints.insert(key),
                    None => !seen_ids.insert(*case),
                };
                if duplicate {
                    errors.push(Error::verify("duplicate case value in switch"));
                }
                let constant = module.constant(*case);
                if constant.ty != value.ty {
                    errors.push(Error::verify(
                        "Switch constants must all be same type as switch value!",
                    ));
                }
                check_block(function, *block, errors, "switch case target");
            }
        }
        InstKind::ExtractValue { aggregate, indices } => {
            check_operand(
                module,
                function,
                *aggregate,
                errors,
                "extractvalue aggregate",
            );
            match module.types.aggregate_indexed(aggregate.ty, indices) {
                Some(expected) if result_ty == Some(expected) => {}
                Some(_) => errors.push(Error::verify(
                    "extractvalue result type does not match the indexed element",
                )),
                None => errors.push(Error::verify(
                    "extractvalue indices do not match the aggregate",
                )),
            }
        }
        InstKind::InsertValue { data } => {
            let InsertValueData {
                aggregate,
                value,
                indices,
            } = &**data;
            check_operand(
                module,
                function,
                *aggregate,
                errors,
                "insertvalue aggregate",
            );
            check_operand(module, function, *value, errors, "insertvalue value");
            match module.types.aggregate_indexed(aggregate.ty, indices) {
                Some(expected) if expected == value.ty => {}
                Some(_) => errors.push(Error::verify(
                    "insertvalue value type does not match the indexed element",
                )),
                None => errors.push(Error::verify(
                    "insertvalue indices do not match the aggregate",
                )),
            }
            if result_ty != Some(aggregate.ty) {
                errors.push(Error::verify(
                    "insertvalue result type does not match the aggregate",
                ));
            }
        }
        InstKind::ExtractElement { vector, index } => {
            check_operand(module, function, *vector, errors, "extractelement vector");
            check_operand(module, function, *index, errors, "extractelement index");
            match module.types.vector_element(vector.ty) {
                Some(expected) if result_ty == Some(expected) => {}
                Some(_) => errors.push(Error::verify(
                    "extractelement result type does not match the vector element",
                )),
                None => errors.push(Error::verify("extractelement operand is not a vector")),
            }
            if !matches!(module.types.get(index.ty), Type::Int(_)) {
                errors.push(Error::verify("extractelement index is not an integer"));
            }
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            check_operand(module, function, *vector, errors, "insertelement vector");
            check_operand(module, function, *value, errors, "insertelement value");
            check_operand(module, function, *index, errors, "insertelement index");
            match module.types.vector_element(vector.ty) {
                Some(element) if element == value.ty => {}
                Some(_) => errors.push(Error::verify(
                    "insertelement value type does not match the vector element",
                )),
                None => errors.push(Error::verify("insertelement operand is not a vector")),
            }
            if !matches!(module.types.get(index.ty), Type::Int(_)) {
                errors.push(Error::verify("insertelement index is not an integer"));
            }
            if result_ty != Some(vector.ty) {
                errors.push(Error::verify(
                    "insertelement result type does not match the vector",
                ));
            }
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            check_operand(
                module,
                function,
                *first,
                errors,
                "shufflevector first vector",
            );
            check_operand(
                module,
                function,
                *second,
                errors,
                "shufflevector second vector",
            );
            check_operand(module, function, *mask, errors, "shufflevector mask");
            if !matches!(mask.kind(), OperandKind::Const(_)) {
                errors.push(Error::verify("shufflevector mask is not a constant"));
            }
            match module.types.vector_info(first.ty) {
                Some((elem, _, scalable)) => {
                    if second.ty != first.ty {
                        errors.push(Error::verify(
                            "shufflevector operands must have the same type",
                        ));
                    }
                    match module.types.vector_info(mask.ty) {
                        Some((mask_elem, mask_len, mask_scalable)) => {
                            if scalable != mask_scalable {
                                errors.push(Error::verify(
                                    "shufflevector operands and mask must agree on scalability",
                                ));
                            }
                            if !matches!(module.types.get(mask_elem), Type::Int(32)) {
                                errors.push(Error::verify(
                                    "shufflevector mask element type must be i32",
                                ));
                            }
                            if result_ty.and_then(|id| module.types.vector_info(id))
                                != Some((elem, mask_len, mask_scalable))
                            {
                                errors.push(Error::verify(
                                    "shufflevector result type does not match the mask",
                                ));
                            }
                        }
                        None => errors.push(Error::verify("shufflevector mask is not a vector")),
                    }
                }
                None => errors.push(Error::verify("shufflevector first operand is not a vector")),
            }
        }
        InstKind::Freeze { value } => {
            check_operand(module, function, *value, errors, "freeze value");
            if let Some(result_ty) = result_ty
                && result_ty != value.ty
            {
                errors.push(Error::verify(
                    "freeze result type does not match its operand",
                ));
            }
        }
        InstKind::Fence { ordering, .. } => {
            if !ordering.is_fence_valid() {
                errors.push(Error::verify(
                    "fence ordering must be acquire, release, acq_rel, or seq_cst",
                ));
            }
        }
        InstKind::VaArg { list, ty } => {
            check_operand(module, function, *list, errors, "va_arg list");
            if module.types.is_valid(list.ty)
                && !matches!(module.types.get(list.ty), Type::Pointer(_))
            {
                errors.push(Error::verify("va_arg list is not a pointer"));
            }
            if !module.types.is_valid(*ty) {
                errors.push(Error::verify("va_arg result type is invalid"));
            } else if matches!(
                module.types.get(*ty),
                Type::Array { .. } | Type::Struct { .. }
            ) {
                // No target lowers it, so frontends expand it first.
                errors.push(Error::verify(
                    "va_arg with an aggregate type is not supported",
                ));
            } else if let Some(result_ty) = result_ty
                && result_ty != *ty
            {
                errors.push(Error::verify(
                    "va_arg result type does not match its declared type",
                ));
            }
        }
        InstKind::IndirectBr {
            address,
            destinations,
        } => {
            check_operand(module, function, *address, errors, "indirectbr address");
            if module.types.is_valid(address.ty)
                && !matches!(module.types.get(address.ty), Type::Pointer(_))
            {
                errors.push(Error::verify("indirectbr address is not a pointer"));
            }
            for destination in destinations {
                check_block(function, *destination, errors, "indirectbr destination");
            }
        }
        InstKind::Unreachable => {}
    }
}

fn comparison_result_ok(
    module: &Module,
    operand_ty: crate::ty::TypeId,
    result_ty: crate::ty::TypeId,
) -> bool {
    match module.types.vector_info(operand_ty) {
        Some((_, len, scalable)) => match module.types.vector_info(result_ty) {
            Some((elem, result_len, result_scalable)) => {
                result_len == len
                    && result_scalable == scalable
                    && matches!(module.types.get(elem), Type::Int(1))
            }
            None => false,
        },
        None => matches!(module.types.get(result_ty), Type::Int(1)),
    }
}

fn is_i1_or_vector_i1(module: &Module, ty: crate::ty::TypeId) -> bool {
    match module.types.get(ty) {
        Type::Int(1) => true,
        Type::Vector { elem, .. } => matches!(module.types.get(*elem), Type::Int(1)),
        _ => false,
    }
}

fn verify_const_expr(
    module: &Module,
    result_ty: crate::ty::TypeId,
    expr: &ConstExpr,
    errors: &mut Vec<VerifyError>,
) {
    match expr {
        ConstExpr::InsertElement { .. }
        | ConstExpr::ShuffleVector { .. }
        | ConstExpr::Ptrauth { .. } => {}
        ConstExpr::ExtractElement { vector, index } => {
            if !module.types.is_valid(result_ty) {
                errors.push(Error::verify(
                    "extractelement constant expression has an invalid result type",
                ));
            } else if module.types.vector_element(vector.ty) != Some(result_ty) {
                errors.push(Error::verify(
                    "extractelement constant expression result type does not match the vector element",
                ));
            }
            if !matches!(module.types.get(index.ty), Type::Int(_)) {
                errors.push(Error::verify(
                    "extractelement constant expression index is not an integer",
                ));
            }
            check_const_operand(module, *vector, errors, "extractelement constant vector");
            check_const_operand(module, *index, errors, "extractelement constant index");
        }
        ConstExpr::Gep(gep) => {
            let source_ty = gep.source_ty;
            let ptr = gep.ptr;
            let indices = &gep.indices;
            if !module.types.is_valid(result_ty) {
                errors.push(Error::verify(
                    "getelementptr constant expression has an invalid result type",
                ));
            } else if !matches!(module.types.get(result_ty), Type::Pointer(_))
                && !matches!(
                    module.types.get(result_ty),
                    Type::Vector { elem, .. }
                        if matches!(module.types.get(*elem), Type::Pointer(_))
                )
            {
                errors.push(Error::verify(
                    "getelementptr constant expression does not produce a pointer",
                ));
            }
            check_const_operand(module, ptr, errors, "getelementptr constant base");
            for index in indices {
                check_const_operand(module, index.value, errors, "getelementptr constant index");
            }
            verify_gep(module, Some(result_ty), source_ty, ptr.ty, indices, errors);
        }
        ConstExpr::Cast { op, value } => {
            if !module.types.is_valid(result_ty) {
                errors.push(Error::verify(
                    "cast constant expression has an invalid result type",
                ));
            } else if module.types.is_valid(value.ty) {
                verify_cast(module, value.ty, result_ty, *op, errors);
            }
            check_const_operand(module, *value, errors, "cast constant operand");
        }
        ConstExpr::DsoLocalEquivalent { value } => {
            check_const_operand(module, *value, errors, "dso_local_equivalent operand");
        }
        ConstExpr::NoCfi { value } => {
            check_const_operand(module, *value, errors, "no_cfi operand");
            let is_global_value = match value.kind() {
                OperandKind::Function(_) | OperandKind::Global(_) => true,
                OperandKind::Const(id) => matches!(
                    module.constant(id).kind,
                    ConstKind::Function(_) | ConstKind::Global(_)
                ),
                _ => false,
            };
            if !is_global_value {
                errors.push(Error::verify("no_cfi operand is not a global value"));
            }
        }
        ConstExpr::Unary { value, .. } => {
            check_const_operand(module, *value, errors, "unary constant operand");
        }
        ConstExpr::Select {
            cond,
            true_value,
            false_value,
        } => {
            check_const_operand(module, *cond, errors, "select condition");
            check_const_operand(module, *true_value, errors, "select true value");
            check_const_operand(module, *false_value, errors, "select false value");
        }
        ConstExpr::Cmp { lhs, rhs, .. } => {
            if !module.types.is_valid(result_ty) {
                errors.push(Error::verify(
                    "cmp constant expression has an invalid result type",
                ));
            }
            check_const_operand(module, *lhs, errors, "cmp constant operand");
            check_const_operand(module, *rhs, errors, "cmp constant operand");
        }
        ConstExpr::Binary { lhs, rhs, .. } => {
            if !module.types.is_valid(result_ty) {
                errors.push(Error::verify(
                    "binary constant expression has an invalid result type",
                ));
            }
            check_const_operand(module, *lhs, errors, "binary constant operand");
            check_const_operand(module, *rhs, errors, "binary constant operand");
        }
    }
}

fn check_const_operand(
    module: &Module,
    operand: Operand,
    errors: &mut Vec<VerifyError>,
    what: &str,
) {
    match operand.kind() {
        OperandKind::Const(id) => match module.constants.try_get(id) {
            Some(constant) if constant.ty == operand.ty => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} type does not match the constant"
            ))),
            None => errors.push(malformed(format!("{what} constant is out of range"))),
        },
        OperandKind::Global(id) => match module.globals.try_get(id) {
            Some(global) if module.types.is_valid(global.ty) => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} refers to an undefined global"
            ))),
            None => errors.push(malformed(format!("{what} global is out of range"))),
        },
        OperandKind::Function(id) => match module.functions.try_get(id) {
            Some(function) if module.types.is_valid(function.ty) => {}
            Some(function) if module.name(function.name).starts_with("llvm.") => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} refers to an undefined function"
            ))),
            None => errors.push(malformed(format!("{what} function is out of range"))),
        },
        OperandKind::Local(_) => {
            errors.push(Error::verify(format!("{what} is a local value")));
        }
        OperandKind::Metadata(_) => {
            errors.push(Error::verify(format!("{what} is metadata")));
        }
    }
}

fn check_callee_pointer(
    module: &Module,
    callee: Operand,
    errors: &mut Vec<VerifyError>,
    what: &str,
) {
    let ty = match callee.kind() {
        // Symbol operands carry their value type; the operand itself is an
        // address, so only local and constant callees need a pointer check.
        OperandKind::Function(_) | OperandKind::Global(_) => return,
        _ => callee.ty,
    };
    if module.types.is_valid(ty) && !matches!(module.types.get(ty), Type::Pointer(_)) {
        errors.push(Error::verify(format!("{what} must have pointer type")));
    }
}

fn check_operand(
    module: &Module,
    function: &Function,
    operand: Operand,
    errors: &mut Vec<VerifyError>,
    what: &str,
) {
    match operand.kind() {
        OperandKind::Local(id) => {
            if id as usize >= function.locals.len() {
                errors.push(malformed(format!("{what} local value is out of range")));
            } else if function.local_type(id) != operand.ty {
                errors.push(Error::verify(format!(
                    "{what} type does not match the local value"
                )));
            } else {
                let local = function.local(id);
                if !local.is_param() && local.def().is_none() {
                    errors.push(Error::verify(format!(
                        "{what} refers to a local value that is never defined"
                    )));
                }
            }
        }
        OperandKind::Const(id) => match module.constants.try_get(id) {
            Some(constant) if constant.ty == operand.ty => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} type does not match the constant"
            ))),
            None => errors.push(malformed(format!("{what} constant is out of range"))),
        },
        OperandKind::Global(id) => match module.globals.try_get(id) {
            Some(global) if module.types.is_valid(global.ty) => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} refers to an undefined global"
            ))),
            None => errors.push(malformed(format!("{what} global is out of range"))),
        },
        OperandKind::Function(id) => match module.functions.try_get(id) {
            Some(function_ref) if module.types.is_valid(function_ref.ty) => {}
            Some(function_ref) if module.name(function_ref.name).starts_with("llvm.") => {}
            Some(_) => errors.push(Error::verify(format!(
                "{what} refers to an undefined function"
            ))),
            None => errors.push(malformed(format!("{what} function is out of range"))),
        },
        OperandKind::Metadata(id) => {
            if module.metadata.try_get(id).is_none() {
                errors.push(malformed(format!("{what} metadata is out of range")));
            } else if !matches!(module.types.get(operand.ty), Type::Metadata) {
                errors.push(Error::verify(format!(
                    "{what} metadata has a non-metadata type"
                )));
            }
        }
    }
}

fn verify_alias(
    module: &Module,
    global: &Global,
    aliasee: crate::constant::ConstId,
    errors: &mut Vec<VerifyError>,
) {
    let name = module.name(global.name);
    if !aliasee_is_definition(module, aliasee, 0) {
        errors.push(Error::verify(format!(
            "alias @{name} must point to a definition"
        )));
    }
}

fn verify_ifunc_resolver(
    module: &Module,
    global: &Global,
    resolver: crate::constant::ConstId,
    errors: &mut Vec<VerifyError>,
) {
    let name = module.name(global.name);
    let Some(function) = resolver_function(module, resolver, 0) else {
        errors.push(Error::verify(format!(
            "ifunc @{name} must have a function resolver"
        )));
        return;
    };
    // A placeholder from a reference that was never defined has no type.
    // LLParser rejects it ("use of undefined value"); without the type there
    // is nothing more to check.
    let Some(function) = module
        .functions
        .try_get(function)
        .filter(|function| module.types.is_valid(function.ty))
    else {
        errors.push(Error::verify(format!(
            "ifunc @{name} resolver is undefined"
        )));
        return;
    };
    if function.is_declaration {
        errors.push(Error::verify(format!(
            "ifunc @{name} resolver must be a definition"
        )));
    }
    let returns_pointer = match module.types.get(function.ty) {
        Type::Function { ret, .. } => matches!(module.types.get(*ret), Type::Pointer(_)),
        _ => false,
    };
    if !returns_pointer {
        errors.push(Error::verify(format!(
            "ifunc @{name} resolver must return a pointer"
        )));
    }
}

fn resolver_function(
    module: &Module,
    id: crate::constant::ConstId,
    depth: u32,
) -> Option<crate::function::FuncId> {
    if depth > 16 {
        return None;
    }
    match &module.constant(id).kind {
        ConstKind::Function(function) => Some(*function),
        ConstKind::Global(global) => module
            .globals
            .try_get(*global)
            .filter(|global| global.kind == GlobalKind::Alias)
            .and_then(|global| global.init)
            .and_then(|init| resolver_function(module, init, depth + 1)),
        ConstKind::Expr(ConstExpr::Cast { value, .. }) => match value.kind() {
            OperandKind::Const(id) => resolver_function(module, id, depth + 1),
            _ => None,
        },
        _ => None,
    }
}

fn aliasee_is_definition(module: &Module, id: crate::constant::ConstId, depth: u32) -> bool {
    if depth > 16 {
        return false;
    }
    match &module.constant(id).kind {
        ConstKind::Global(global) => module.globals.try_get(*global).is_some_and(|global| {
            if global.kind.is_alias() {
                global
                    .init
                    .is_some_and(|init| aliasee_is_definition(module, init, depth + 1))
            } else {
                global.init.is_some()
            }
        }),
        ConstKind::Function(function) => module
            .functions
            .try_get(*function)
            .is_some_and(|function| !function.is_declaration),
        ConstKind::Expr(ConstExpr::Cast { value, .. }) => match value.kind() {
            OperandKind::Const(id) => aliasee_is_definition(module, id, depth + 1),
            _ => false,
        },
        ConstKind::Expr(ConstExpr::Gep(gep)) => match gep.ptr.kind() {
            OperandKind::Const(id) => aliasee_is_definition(module, id, depth + 1),
            _ => false,
        },
        ConstKind::Expr(ConstExpr::Binary { lhs, .. }) => match lhs.kind() {
            OperandKind::Const(id) => aliasee_is_definition(module, id, depth + 1),
            _ => false,
        },
        _ => false,
    }
}

fn verify_block_address(
    module: &Module,
    ty: crate::ty::TypeId,
    function_id: crate::function::FuncId,
    block: crate::function::BlockId,
    errors: &mut Vec<VerifyError>,
) {
    if !matches!(module.types.get(ty), Type::Pointer(_)) {
        errors.push(Error::verify("blockaddress type is not a pointer"));
    }
    let Some(function) = module.functions.try_get(function_id) else {
        errors.push(Error::verify("blockaddress function is undefined"));
        return;
    };
    if function.blocks.try_get(block).is_none() {
        errors.push(Error::verify("blockaddress block is undefined"));
        return;
    }
    if !function.is_block_defined(block) {
        errors.push(Error::verify("blockaddress block is not defined"));
    }
}

fn check_token_operand(
    module: &Module,
    function: &Function,
    operand: Operand,
    errors: &mut Vec<VerifyError>,
    what: &str,
) {
    check_operand(module, function, operand, errors, what);
    if !matches!(module.types.get(operand.ty), Type::Token) {
        errors.push(Error::verify(format!("{what} is not token")));
    }
}

fn check_block(
    function: &Function,
    block: crate::function::BlockId,
    errors: &mut Vec<VerifyError>,
    what: &str,
) {
    if block.index() >= function.blocks.len() {
        errors.push(malformed(format!("{what} is out of range")));
    }
}

#[allow(dead_code)]
fn constant_is_valid(module: &Module, id: crate::constant::ConstId) -> bool {
    match module.constants.try_get(id) {
        Some(constant) => match constant.kind {
            ConstKind::Global(global) => module.globals.try_get(global).is_some(),
            ConstKind::Function(function) => module.functions.try_get(function).is_some(),
            _ => true,
        },
        None => false,
    }
}

#[allow(dead_code)]
fn local_is_defined(function: &Function, id: LocalId) -> bool {
    (id as usize) < function.locals.len()
}

fn scalar_and_scalable(module: &Module, ty: TypeId) -> (TypeId, bool) {
    match module.types.get(ty) {
        Type::Vector { elem, scalable, .. } => (*elem, *scalable),
        _ => (ty, false),
    }
}

fn atomic_operand_size_ok(module: &Module, ty: TypeId) -> bool {
    module
        .type_bit_width(ty)
        .is_some_and(|bits| bits >= 8 && bits.is_power_of_two())
}

fn atomic_memory_type_ok(module: &Module, ty: TypeId) -> bool {
    let (scalar, _) = scalar_and_scalable(module, ty);
    matches!(
        module.types.get(scalar),
        Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_)
    )
}

fn atomic_rmw_type_ok(module: &Module, op: AtomicRmwOp, ty: TypeId) -> bool {
    let is_vector = matches!(module.types.get(ty), Type::Vector { .. });
    let (scalar, scalable) = scalar_and_scalable(module, ty);
    if op == AtomicRmwOp::Xchg {
        return !is_vector
            && matches!(
                module.types.get(scalar),
                Type::Int(_) | Type::Float(_) | Type::Pointer(_)
            );
    }
    if scalable {
        return false;
    }
    if op.is_float() {
        matches!(module.types.get(scalar), Type::Float(_))
    } else {
        matches!(module.types.get(scalar), Type::Int(_))
    }
}

fn cmpxchg_type_ok(module: &Module, ty: TypeId) -> bool {
    !matches!(module.types.get(ty), Type::Vector { .. })
        && matches!(module.types.get(ty), Type::Int(_) | Type::Pointer(_))
}
