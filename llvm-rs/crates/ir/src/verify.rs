//! Structural verifier for the first Track B IR slice.

use std::collections::HashSet;

use llvm_rust_support::{Error, FastHashMap, FastHashSet};

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::debug::DebugKind;
use crate::function::{BlockId, FuncId, Function, LocalId};
use crate::inline_asm::{ConstraintKind, parse_constraints};
use crate::inst::{
    AtomicOrdering, AtomicRmwOp, CallData, CastOp, CmpXchgData, GepIndex, InsertValueData, InstId,
    InstKind, Instruction, LandingPadClause, TailKind,
};
use crate::intrinsic_types::Intrinsic;
use crate::module::{GlobalId, Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::{Type, TypeId, TypeTable};
use crate::value::{Operand, OperandKind};
use crate::verify_attrs::{
    AttrCheckCache, Call, ELEMENTTYPE, verify_call_attributes, verify_function_attributes,
};
use crate::verify_debug::by_kind;
use crate::verify_globals::GlobalValue;
use crate::verify_intrinsics::verify_intrinsic_call;

/// Verification error type.
pub type VerifyError = Error;

/// Verifies module structure. Returns every error found.
pub fn verify_module(module: &Module) -> Result<(), Vec<VerifyError>> {
    let mut errors = verify_module_tables(module);
    let mut checked = AttrCheckCache::default();
    let taken = FastHashSet::default();
    for (id, function) in module.functions.iter() {
        verify_function_entry(module, id, function, &taken, &mut checked, &mut errors);
    }
    verify_module_tail(module, errors)
}

/// Verifies the types and the constants of a module.
pub fn verify_module_tables(module: &Module) -> Vec<VerifyError> {
    let mut errors = Vec::new();

    let reaches_cycle = types_reaching_a_cycle(&module.types);
    for (id, ty) in module.types.iter() {
        if let Type::Struct {
            name: Some(name), ..
        } = ty
        {
            if !module.types.is_defined(id) {
                errors.push(Error::verify(format!(
                    "type {} is referenced but never defined",
                    module.types.display(id)
                )));
            } else if reaches_cycle[id as usize] {
                errors.push(Error::verify(format!(
                    "identified structure type '{}' is recursive",
                    crate::ty::struct_name(name)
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
    let taken = FastHashSet::default();
    let mut checked = AttrCheckCache::default();
    ids.iter()
        .map(|&id| {
            let mut errors = Vec::new();
            if let Some(function) = module.functions.try_get(id) {
                verify_function_entry(module, id, function, &taken, &mut checked, &mut errors);
            }
            errors
        })
        .collect()
}

fn verify_function_entry(
    module: &Module,
    id: FuncId,
    function: &Function,
    taken: &FastHashSet<FuncId>,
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
    let Some((ret, params, varargs)) = module.function_type(id) else {
        errors.push(Error::verify(format!(
            "function @{} does not have a function type",
            module.name(function.name)
        )));
        return;
    };
    let value = GlobalValue {
        linkage: function.linkage,
        visibility: function.visibility,
        dll_storage: function.dll_storage(),
        is_dso_local: function.dso_local,
        is_declaration: function.is_declaration,
        has_comdat: function.comdat().is_some(),
    };
    if let Some(message) = value.error() {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Function(id)]);
        errors.push(error);
    }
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
    // Each part of visitFunction that fails ends it, but for the checks in
    // verifyFunctionAttrs and in verifyFunctionMetadata.
    let mut goes_on = verify_function_attributes(
        module,
        id,
        function,
        (ret, &params, varargs),
        checked,
        errors,
    );
    if goes_on && let Some(error) = function_value_error(module, id, ret, &params) {
        errors.push(error);
        goes_on = false;
    }
    if goes_on && !function.metadata().is_empty() {
        verify_function_metadata(module, function, errors);
    }
    if function.is_declaration {
        let attachment_error = goes_on
            .then(|| function_attachment_error(id, function))
            .flatten();
        goes_on &= attachment_error.is_none();
        errors.extend(attachment_error);
        if goes_on {
            verify_intrinsic_declaration(module, id, function, taken, errors);
        }
        return;
    }
    if goes_on && module.name(function.name).starts_with("llvm.") {
        let mut error = Error::verify("llvm intrinsics cannot be defined!");
        push_dumps(&mut error, &[Dump::Function(id)]);
        errors.push(error);
        goes_on = false;
    }
    let predecessors = Predecessors::of(function);
    if goes_on && let Some(entry) = function.entry() {
        let message = if !predecessors.get(entry).is_empty() {
            Some("Entry block to function must not have predecessors!")
        } else if taken.contains(&id) {
            Some("blockaddress may not be used with the entry block!")
        } else {
            None
        };
        if let Some(message) = message {
            let mut error = Error::verify(message);
            push_dumps(&mut error, &[Dump::Block(id, entry)]);
            errors.push(error);
            goes_on = false;
        }
    }
    if goes_on {
        errors.extend(function_attachment_error(id, function));
    }
    if function.entry().is_none() {
        errors.push(Error::verify(format!(
            "function @{} has a body but no entry block",
            module.name(function.name)
        )));
    }
    verify_function(module, id, function, ret, &predecessors, checked, errors);
}

/// The first of the types that only an intrinsic may take or return, and
/// what to call it.
#[inline]
fn intrinsic_only_type(module: &Module, types: &[TypeId]) -> Option<(usize, &'static str)> {
    types
        .iter()
        .enumerate()
        .find_map(|(index, &ty)| match module.types.get(ty) {
            Type::Metadata => Some((index, "metadata")),
            // Type::isTokenLikeTy
            Type::Token => Some((index, "token")),
            Type::Target { name, .. } if **name == *"amdgpu.stridemark" => Some((index, "token")),
            _ => None,
        })
}

/// What only an intrinsic may take or return, in another function.
fn function_value_error(
    module: &Module,
    id: FuncId,
    ret: TypeId,
    params: &[TypeId],
) -> Option<VerifyError> {
    let param = intrinsic_only_type(module, params);
    // A function type does not return metadata.
    if param.is_none() && intrinsic_only_type(module, &[ret]).is_none()
        || module
            .name(module.functions.get(id).name)
            .starts_with("llvm.")
    {
        return None;
    }
    let (message, param) = match param {
        Some((index, what)) => (
            format!("Function takes {what} but isn't an intrinsic"),
            Some(Dump::Param(id, index as LocalId)),
        ),
        None => (
            "Function returns a token but isn't an intrinsic".to_string(),
            None,
        ),
    };
    let mut error = Error::verify(message);
    let dumps: Vec<Dump> = param.into_iter().chain([Dump::Function(id)]).collect();
    push_dumps(&mut error, &dumps);
    Some(error)
}

/// What only a call of an intrinsic may pass or return, in another call.
fn call_value_error(module: &Module, data: &CallData) -> Option<VerifyError> {
    let Type::Function { ret, params, .. } = module.types.get(data.fn_ty) else {
        return None;
    };
    let param = intrinsic_only_type(module, params);
    if param.is_none() && intrinsic_only_type(module, &[*ret]).is_none() {
        return None;
    }
    let callee = match data.callee.kind() {
        OperandKind::Function(id) => module.functions.try_get(id),
        _ => None,
    };
    if callee.is_some_and(|callee| module.name(callee.name).starts_with("llvm.")) {
        return None;
    }
    if let Some((_, what)) = param {
        return Some(Error::verify(format!(
            "Function has {what} parameter but isn't an intrinsic"
        )));
    }
    // A function of another type is not what C++ calls the called function.
    callee
        .is_none_or(|callee| callee.ty != data.fn_ty)
        .then(|| {
            without_dump(Error::verify(
                "Return type cannot be token for indirect call!",
            ))
        })
}

fn verify_function_absolute_symbol(
    module: &Module,
    id: FuncId,
    function: &Function,
    errors: &mut Vec<VerifyError>,
) {
    let bits = module.layout_specs().index_size_in_bits(function.addrspace) as u32;
    for attachment in function.metadata() {
        if attachment.kind != "absolute_symbol" {
            continue;
        }
        let Some(error) = crate::verify_metadata_checks::range_like_error(
            module,
            attachment.node,
            bits,
            crate::verify_metadata_checks::RangeLike::AbsoluteSymbol,
        ) else {
            continue;
        };
        let mut verify_error = Error::verify(error.message);
        match error.dump {
            crate::verify_metadata_checks::RangeDump::Metadata => {
                push_dumps(&mut verify_error, &[Dump::Metadata(attachment.node)]);
            }
            crate::verify_metadata_checks::RangeDump::Value => {
                push_dumps(&mut verify_error, &[Dump::Function(id)]);
            }
        }
        errors.push(verify_error);
    }
}

/// `Verifier::verifyFunctionMetadata`: what the attachments of a function or
/// a declaration must have in them. It ends at the first error, unless that
/// is one of `verifyUnknownProfileMetadata`.
fn verify_function_metadata(module: &Module, function: &Function, errors: &mut Vec<VerifyError>) {
    for attachment in by_kind(function.metadata()).iter() {
        let Some((count, operands)) = metadata_operand_prefix(module, attachment.node) else {
            continue;
        };
        let is_unknown_profile = attachment.kind == "prof"
            && count >= 2
            && metadata_string(module, &operands[0]) == Some(b"unknown");
        let message = match attachment.kind.as_str() {
            "prof" if is_unknown_profile => unknown_profile_error(module, count, &operands),
            "prof" => profile_error(module, count, &operands),
            "kcfi_type" => kcfi_type_error(module, count, &operands),
            "reqd_work_group_size" => work_group_error(module, count, &operands),
            _ => None,
        };
        let Some(message) = message else {
            continue;
        };
        let mut error = Error::verify(message);
        // C++ does not print the node for the other errors of such a profile.
        if !is_unknown_profile || count != 2 {
            push_dumps(&mut error, &[Dump::Metadata(attachment.node)]);
        }
        errors.push(error);
        if !is_unknown_profile {
            return;
        }
    }
}

/// `Verifier::verifyUnknownProfileMetadata`.
fn unknown_profile_error(
    module: &Module,
    count: usize,
    operands: &[MetadataOperand; 3],
) -> Option<&'static str> {
    if count != 2 {
        return Some("'unknown' !prof should have a single additional operand");
    }
    match metadata_string(module, &operands[1]) {
        None => Some("'unknown' !prof should have an additional operand of type string"),
        Some(b"") => Some("the 'unknown' !prof operand should not be an empty string"),
        Some(_) => None,
    }
}

fn profile_error(
    module: &Module,
    count: usize,
    operands: &[MetadataOperand; 3],
) -> Option<&'static str> {
    if count < 2 {
        return Some("!prof annotations should have no less than 2 operands");
    }
    if matches!(operands[0], MetadataOperand::Null) {
        return Some("first operand should not be null");
    }
    match metadata_string(module, &operands[0]) {
        None => return Some("expected string with name of the !prof annotation"),
        Some(b"function_entry_count") => {}
        Some(_) => return Some("first operand should be 'function_entry_count'"),
    }
    if matches!(operands[1], MetadataOperand::Null) {
        return Some("second operand should not be null");
    }
    metadata_constant(module, &operands[1])
        .is_none()
        .then_some("expected integer argument to function_entry_count")
}

fn kcfi_type_error(
    module: &Module,
    count: usize,
    operands: &[MetadataOperand; 3],
) -> Option<&'static str> {
    if count != 1 {
        return Some("!kcfi_type must have exactly one operand");
    }
    if matches!(operands[0], MetadataOperand::Null) {
        return Some("!kcfi_type operand must not be null");
    }
    let Some((ty, value)) = metadata_constant(module, &operands[0]) else {
        return Some("expected a constant operand for !kcfi_type");
    };
    match module.types.get(ty) {
        Type::Int(bits) if matches!(module.constant(value).kind, ConstKind::Int(_)) => {
            (*bits != 32).then_some("expected a 32-bit integer constant operand for !kcfi_type")
        }
        _ => Some("expected a constant integer operand for !kcfi_type"),
    }
}

fn work_group_error(
    module: &Module,
    count: usize,
    operands: &[MetadataOperand; 3],
) -> Option<&'static str> {
    if count != 3 {
        return Some("reqd_work_group_size must have exactly three operands");
    }
    let mut product = 1u64;
    for operand in operands {
        let value = match metadata_constant(module, operand) {
            Some((ty, value)) if matches!(module.types.get(ty), Type::Int(_)) => {
                module.constant(value).kind.clone()
            }
            _ => ConstKind::Undef,
        };
        let ConstKind::Int(value) = value else {
            return Some("reqd_work_group_size operands must be integer constants");
        };
        let Ok(size) = u64::try_from(value) else {
            return Some("reqd_work_group_size operands must fit in 64 bits");
        };
        match product.checked_mul(size) {
            Some(next) => product = next,
            None => return Some("reqd_work_group_size product must fit in 64 bits"),
        }
    }
    None
}

/// The text of an `MDString`.
pub(crate) fn metadata_string<'a>(
    module: &'a Module,
    operand: &MetadataOperand,
) -> Option<&'a [u8]> {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => match module.metadata(*id) {
            Metadata::String(text) => Some(text.as_ref()),
            _ => None,
        },
        MetadataOperand::Null => None,
    }
}

/// The type and the value of a `ConstantAsMetadata`.
pub(crate) fn metadata_constant(
    module: &Module,
    operand: &MetadataOperand,
) -> Option<(TypeId, ConstId)> {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => match module.metadata(*id) {
            Metadata::Value { ty, value } => Some((*ty, *value)),
            _ => None,
        },
        MetadataOperand::Null => None,
    }
}

/// The attachments that a function may not have, or only one of. `!dbg` is
/// checked with the debug info.
fn function_attachment_error(id: FuncId, function: &Function) -> Option<VerifyError> {
    let attachments = by_kind(function.metadata());
    let mut attachments = attachments.iter();
    if function.is_declaration {
        return attachments
            .any(|attachment| attachment.kind == "prof")
            .then(|| {
                let mut error =
                    Error::verify("function declaration may not have a !prof attachment");
                push_dumps(&mut error, &[Dump::Function(id)]);
                error
            });
    }
    let mut before = "";
    let second = attachments.find(|attachment| {
        let kind = attachment.kind.as_str();
        std::mem::replace(&mut before, kind) == kind && matches!(kind, "prof" | "kcfi_type")
    })?;
    let mut error = Error::verify(format!(
        "function must have a single !{} attachment",
        second.kind
    ));
    push_dumps(
        &mut error,
        &[Dump::Function(id), Dump::Metadata(second.node)],
    );
    Some(error)
}

/// Verifies the rest of a module, after its tables and its functions, whose
/// errors are `errors`: C++ LLVM checks the functions first.
pub fn verify_module_tail(
    module: &Module,
    mut errors: Vec<VerifyError>,
) -> Result<(), Vec<VerifyError>> {
    let taken = functions_with_address_taken(module);
    if !taken.is_empty() {
        // The module is invalid. An intrinsic whose address is taken has its
        // error where the intrinsic is, so the functions are checked again.
        errors = verify_module_tables(module);
        let mut checked = AttrCheckCache::default();
        for (id, function) in module.functions.iter() {
            verify_function_entry(module, id, function, &taken, &mut checked, &mut errors);
        }
    }
    crate::verify_globals::verify_global_variables(module, &mut errors);
    crate::verify_globals::verify_aliases(module, &mut errors);
    verify_metadata(module, &mut errors);
    crate::verify_debug::verify_debug_info(module, &mut errors);
    crate::verify_module::verify_module_metadata(module, &mut errors);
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
    /// A parameter as an operand: `ptr %p`.
    Param(FuncId, LocalId),
    /// A function as an operand: `ptr @f`.
    Function(FuncId),
    /// A declaration in full: `declare void @f()`.
    Declaration(FuncId),
    /// A global as an operand: `ptr @g`.
    Global(GlobalId),
    /// A constant as an operand: `ptr null`.
    Constant(ConstId),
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

/// The same for a local value that an argument is computed from: the mark,
/// then the local's index.
const LOCAL_MARK: char = '\u{5}';

/// A note with the type that the line of the instruction starts with.
const TYPE_MARK: char = '\u{6}';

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
            Dump::Param(func, local) => format!("{DUMP_MARK}P {} {local}", func.raw()),
            Dump::Function(func) => format!("{DUMP_MARK}F {}", func.raw()),
            Dump::Declaration(func) => format!("{DUMP_MARK}D {}", func.raw()),
            Dump::Global(global) => format!("{DUMP_MARK}G {}", global.raw()),
            Dump::Constant(id) => format!("{DUMP_MARK}C {}", id.raw()),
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
            "P" => Dump::Param(FuncId::from_raw(number()?), number()?),
            "F" => Dump::Function(FuncId::from_raw(number()?)),
            "D" => Dump::Declaration(FuncId::from_raw(number()?)),
            "G" => Dump::Global(GlobalId::from_raw(number()?)),
            "C" => Dump::Constant(ConstId::from_raw(number()?)),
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

pub(crate) fn without_dump(mut error: VerifyError) -> VerifyError {
    error.notes.push(NO_DUMP.to_string());
    error
}

pub(crate) fn with_arg_dump(mut error: VerifyError, index: usize) -> VerifyError {
    error.notes.push(format!("{ARG_MARK}{index}"));
    error
}

pub(crate) fn with_local_dump(mut error: VerifyError, local: LocalId) -> VerifyError {
    error.notes.push(format!("{LOCAL_MARK}{local}"));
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
    let local = error
        .notes
        .iter()
        .position(|note| note.starts_with(LOCAL_MARK))
        .and_then(|at| error.notes.remove(at)[LOCAL_MARK.len_utf8()..].parse().ok());
    if let Some(local) = local.filter(|local| (*local as usize) < function.locals.len()) {
        // As below: an instruction in full, a parameter as an operand.
        let value = match function.local(local).def() {
            Some(definition) => Dump::Inst(func_id, definition, None),
            None => Dump::Param(func_id, local),
        };
        push_dumps(error, &[value]);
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
    let mut left = crate::print::TEXT_LIMIT;
    for error in errors {
        if error.notes.is_empty() {
            continue;
        }
        let notes = std::mem::take(&mut error.notes);
        let mut line_start = String::new();
        for note in notes {
            if let Some(ty) = note.strip_prefix(TYPE_MARK) {
                if let Ok(ty) = ty.parse()
                    && left > 0
                {
                    line_start = format!(" {}", module.types.display(ty));
                    left = left.saturating_sub(line_start.len());
                }
                continue;
            }
            let Some(dump) = Dump::parse(&note) else {
                if note != NO_DUMP && note != MALFORMED && !note.starts_with([ARG_MARK, LOCAL_MARK])
                {
                    error.notes.push(note);
                }
                continue;
            };
            let first = error.notes.len();
            texts.push_text(dump, &mut left, &mut error.notes);
            if let Some(line) = error.notes.get_mut(first) {
                line.insert_str(0, &line_start);
                line_start.clear();
            }
        }
    }
}

/// An intrinsic may only be the callee of a call with its own function type,
/// as `Function::hasAddressTaken` sees it in the C++ verifier. Any other use
/// (a global initializer, a constant, an argument, a stored value) takes its
/// address. These are the intrinsics with such a use, and the functions with
/// a `blockaddress` of their entry block that something uses.
fn functions_with_address_taken(module: &Module) -> FastHashSet<FuncId> {
    let intrinsics: FastHashSet<FuncId> = module
        .functions
        .iter()
        .filter(|(_, function)| {
            !function.is_placeholder && module.name(function.name).starts_with("llvm.")
        })
        .map(|(id, _)| id)
        .collect();
    let mut taken: FastHashSet<FuncId> = FastHashSet::default();
    let is_entry = |function: FuncId, block| {
        let function = module.functions.try_get(function);
        function.is_some_and(|function| {
            function.entry() == Some(block) && function.is_block_defined(block)
        })
    };
    let names_entry = |kind: &ConstKind| match *kind {
        ConstKind::BlockAddress { function, block } => is_entry(function, block),
        _ => false,
    };
    if intrinsics.is_empty()
        && !module
            .constants
            .values()
            .any(|value| names_entry(&value.kind))
    {
        return taken;
    }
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
                ConstKind::BlockAddress { function, block } => {
                    if is_entry(*function, *block) {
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
    taken
}

/// The checks of `visitFunction` for the declaration of an intrinsic.
fn verify_intrinsic_declaration(
    module: &Module,
    id: FuncId,
    function: &Function,
    taken: &FastHashSet<FuncId>,
    errors: &mut Vec<VerifyError>,
) {
    if taken.contains(&id) {
        errors.push(Error::verify("Invalid user of intrinsic instruction!"));
    } else if !function.is_placeholder
        && let Some(message) = intrinsic_declaration_error(module, function)
    {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Declaration(id)]);
        errors.push(error);
    }
}

/// Why a declaration is not the intrinsic of its name, if so:
/// its type is no signature of it, or its name does not carry its types.
fn intrinsic_declaration_error(module: &Module, function: &Function) -> Option<String> {
    let name = module.name(function.name);
    let intrinsic = Intrinsic::lookup(name)?;
    let overloads = match intrinsic.match_signature(&module.types, function.ty) {
        Ok(overloads) => overloads,
        Err(message) => {
            let is_upgraded = crate::intrinsic_legacy::is_upgraded_signature(
                &module.types,
                intrinsic,
                name,
                function.ty,
            );
            return (!is_upgraded).then_some(message);
        }
    };
    let expected = intrinsic.mangled_name(&module.types, &overloads);
    (!expected.matches(name)).then(|| {
        let suffix = if expected.has_unnamed { ".0" } else { "" };
        format!(
            "Intrinsic name not mangled correctly for type arguments! Should be: {}{suffix}",
            expected.text
        )
    })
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
                // The parser checks what LLParser does, and verify_debug.rs
                // what the Verifier does; here only that every node exists.
                let mut refs = Vec::new();
                match metadata {
                    Metadata::Debug(node) => node.push_metadata_refs(&mut refs),
                    Metadata::Location { location, .. } => location.push_metadata_refs(&mut refs),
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
    for (function_id, function) in module.functions.iter() {
        verify_attachments(module, function.metadata().iter().map(|a| a.node), errors);
        verify_function_absolute_symbol(module, function_id, function, errors);
        crate::verify_metadata_checks::verify_function_annotation(
            module,
            function.metadata(),
            errors,
        );
        // Verifier::verifyNoAliasScopeDecl checks the declarations' lists
        // after the function's instructions.
        let mut scope_declarations = Vec::new();
        let amdgpu = crate::verify_intrinsics::target_is_amdgpu(module);
        let mut metadata_checked = crate::verify_metadata_checks::MetadataCheckCache::default();
        let mut inst_blocks = vec![None; function.insts.len()];
        if amdgpu {
            for (block_id, block) in function.blocks.iter() {
                for &inst in &block.insts {
                    if inst.index() < inst_blocks.len() {
                        inst_blocks[inst.index()] = Some(block_id);
                    }
                }
            }
        }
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
                    let result_ty = instruction_result_ty(function, inst_id);
                    call_signature_error(module, data, result_ty).is_some()
                }
                _ => false,
            };
            if !call_failed {
                if !inst_metadata.metadata.is_empty() {
                    let result_ty = instruction_result_ty(function, inst_id);
                    crate::verify_metadata_checks::verify_instruction_metadata(
                        module,
                        function_id,
                        inst_id,
                        instruction,
                        result_ty,
                        inst_metadata.metadata,
                        &mut metadata_checked,
                        errors,
                    );
                }
                if amdgpu {
                    crate::verify_intrinsics::verify_amdgpu_alloca(
                        module,
                        function_id,
                        inst_id,
                        instruction,
                        inst_blocks[inst_id.index()],
                        errors,
                    );
                }
                if !inst_metadata.metadata.is_empty() {
                    verify_attachments(module, inst_metadata.nodes(), errors);
                }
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
    let amdgpu = crate::verify_intrinsics::target_is_amdgpu(module);
    for (id, global) in module.globals.iter() {
        verify_attachments(module, global.metadata().iter().map(|a| a.node), errors);
        verify_global_metadata(module, id, global, errors);
        if amdgpu && global.addrspace == 13 {
            let mut error = Error::verify("global variable on amdgpu must not be in addrspace(13)");
            push_dumps(&mut error, &[Dump::Global(id)]);
            errors.push(error);
        }
    }
}

fn push_global_metadata_error(
    errors: &mut Vec<VerifyError>,
    id: GlobalId,
    message: &str,
    node: Option<MetadataId>,
) {
    let mut error = Error::verify(message);
    match node {
        Some(node) => push_dumps(&mut error, &[Dump::Global(id), Dump::Metadata(node)]),
        None => push_dumps(&mut error, &[Dump::Global(id)]),
    }
    errors.push(error);
}

fn push_global_range_error(
    errors: &mut Vec<VerifyError>,
    id: GlobalId,
    node: MetadataId,
    error: crate::verify_metadata_checks::RangeError,
) {
    let mut verify_error = Error::verify(error.message);
    match error.dump {
        crate::verify_metadata_checks::RangeDump::Metadata => {
            push_dumps(&mut verify_error, &[Dump::Metadata(node)]);
        }
        crate::verify_metadata_checks::RangeDump::Value => {
            push_dumps(&mut verify_error, &[Dump::Global(id)]);
        }
    }
    errors.push(verify_error);
}

/// `Verifier::visitGlobalValue` for the metadata kinds of a global object.
fn verify_global_metadata(
    module: &Module,
    id: GlobalId,
    global: &crate::module::Global,
    errors: &mut Vec<VerifyError>,
) {
    for attachment in global.metadata() {
        let node = attachment.node;
        let Some(operands) = crate::verify_metadata_checks::node_operands(module, node) else {
            continue;
        };
        let kind = attachment.kind.as_str();
        match kind {
            "associated" => {
                if operands.len() != 1 {
                    push_global_metadata_error(
                        errors,
                        id,
                        "associated metadata must have one operand",
                        Some(node),
                    );
                    continue;
                }
                if matches!(operands[0], MetadataOperand::Null) {
                    push_global_metadata_error(
                        errors,
                        id,
                        "associated metadata must have a global value",
                        Some(node),
                    );
                    continue;
                }
                let Some((ty, value)) = metadata_constant(module, &operands[0]) else {
                    push_global_metadata_error(
                        errors,
                        id,
                        "associated metadata must be ValueAsMetadata",
                        Some(node),
                    );
                    continue;
                };
                if !matches!(module.types.get(ty), Type::Pointer(_)) {
                    push_global_metadata_error(
                        errors,
                        id,
                        "associated value must be pointer typed",
                        Some(node),
                    );
                }
                if matches!(module.constant(value).kind, ConstKind::Global(global) if global == id)
                {
                    push_global_metadata_error(
                        errors,
                        id,
                        "global values should not associate to themselves",
                        Some(node),
                    );
                }
            }
            "implicit.ref" => {
                if global.init.is_none() {
                    push_global_metadata_error(
                        errors,
                        id,
                        "ref metadata must not be placed on a declaration",
                        None,
                    );
                }
                if operands.len() != 1 {
                    push_global_metadata_error(
                        errors,
                        id,
                        "ref metadata must have one operand",
                        Some(node),
                    );
                    continue;
                }
                if matches!(operands[0], MetadataOperand::Null) {
                    push_global_metadata_error(
                        errors,
                        id,
                        "ref metadata must be ValueAsMetadata",
                        Some(node),
                    );
                    continue;
                }
                let Some((ty, value)) = metadata_constant(module, &operands[0]) else {
                    push_global_metadata_error(
                        errors,
                        id,
                        "ref metadata must be ValueAsMetadata",
                        Some(node),
                    );
                    continue;
                };
                if !matches!(module.types.get(ty), Type::Pointer(_)) {
                    push_global_metadata_error(
                        errors,
                        id,
                        "ref value must be pointer typed",
                        Some(node),
                    );
                }
                if matches!(module.constant(value).kind, ConstKind::Global(global) if global == id)
                {
                    push_global_metadata_error(
                        errors,
                        id,
                        "values should not reference themselves",
                        Some(node),
                    );
                }
            }
            "absolute_symbol" => {
                let bits = module.layout_specs().index_size_in_bits(global.addrspace) as u32;
                if let Some(error) = crate::verify_metadata_checks::range_like_error(
                    module,
                    node,
                    bits,
                    crate::verify_metadata_checks::RangeLike::AbsoluteSymbol,
                ) {
                    push_global_range_error(errors, id, node, error);
                }
            }
            "elf_section_properties" => {
                if operands.len() != 2 {
                    push_global_metadata_error(
                        errors,
                        id,
                        "elf_section_properties metadata must have two operands",
                        Some(node),
                    );
                    continue;
                }
                for (index, field) in ["type", "entsize"].into_iter().enumerate() {
                    match metadata_constant(module, &operands[index]) {
                        None => push_global_metadata_error(
                            errors,
                            id,
                            &format!("{field} field must be ConstantAsMetadata"),
                            Some(node),
                        ),
                        Some((ty, _)) if !matches!(module.types.get(ty), Type::Int(_)) => {
                            push_global_metadata_error(
                                errors,
                                id,
                                &format!("{field} field must be ConstantInt"),
                                Some(node),
                            );
                        }
                        Some(_) => {}
                    }
                }
            }
            _ => {}
        }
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
            DebugKind::Expression { .. } => Some(Vec::new()),
            DebugKind::Generic {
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
fn generic_node_operand(module: &Module, operand: Option<MetadataId>) -> MetadataOperand {
    let Some(id) = operand else {
        return MetadataOperand::Null;
    };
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
            DebugKind::Expression { .. } => Some((0, prefix)),
            DebugKind::Generic {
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
            kind => {
                let (count, operands) = specialized_operand_prefix(kind);
                Some((
                    count,
                    operands.map(|operand| generic_node_operand(module, operand)),
                ))
            }
        },
        Metadata::Location { location, .. } => {
            prefix[0] = generic_node_operand(module, location.scope);
            prefix[1] = generic_node_operand(module, location.inlined_at);
            Some((1 + usize::from(location.inlined_at.is_some()), prefix))
        }
        _ => None,
    }
}

/// The operands of a specialized node as its `getImpl` lists them
/// (llvm/lib/IR/DebugInfoMetadata.cpp): the first three, and how many there
/// are, or 4 if there are more.
fn specialized_operand_prefix(kind: &DebugKind) -> (usize, [Option<MetadataId>; 3]) {
    match *kind {
        // These have no operands, or none that are asked for here.
        DebugKind::AssignId
        | DebugKind::Expression { .. }
        | DebugKind::ArgList { .. }
        | DebugKind::Generic { .. } => (0, [None; 3]),
        DebugKind::Enumerator { name, .. } => (1, [name, None, None]),
        DebugKind::LexicalBlock { scope, file, .. }
        | DebugKind::LexicalBlockFile { scope, file, .. } => (2, [file, scope, None]),
        DebugKind::TemplateTypeParameter { name, ty, .. } => (2, [name, ty, None]),
        DebugKind::GlobalVariableExpression {
            variable,
            expression,
        } => (2, [variable, expression, None]),
        DebugKind::Macro { name, value, .. } => (2, [name, value, None]),
        DebugKind::MacroFile { file, nodes, .. } => (2, [file, nodes, None]),
        DebugKind::Label {
            scope, name, file, ..
        } => (3, [scope, name, file]),
        DebugKind::Namespace { scope, name, .. } => (3, [None, scope, name]),
        DebugKind::TemplateValueParameter {
            name, ty, value, ..
        } => (3, [name, ty, value]),
        DebugKind::File {
            filename,
            directory,
            checksum,
            ..
        } => (4, [filename, directory, checksum]),
        DebugKind::BasicType {
            name, scope, file, ..
        }
        | DebugKind::DerivedType {
            name, scope, file, ..
        }
        | DebugKind::FixedPointType {
            name, scope, file, ..
        }
        | DebugKind::SubrangeType {
            name, scope, file, ..
        }
        | DebugKind::CompositeType {
            name, scope, file, ..
        }
        | DebugKind::Module {
            name, scope, file, ..
        }
        | DebugKind::Subprogram {
            name, scope, file, ..
        } => (4, [file, scope, name]),
        DebugKind::StringType { name, .. } => (4, [None, None, name]),
        DebugKind::SubroutineType { .. } => (4, [None; 3]),
        DebugKind::CompileUnit {
            file,
            producer,
            flags,
            ..
        } => (4, [file, producer, flags]),
        DebugKind::GlobalVariable {
            scope, name, file, ..
        }
        | DebugKind::LocalVariable {
            scope, name, file, ..
        } => (4, [scope, name, file]),
        DebugKind::ImportedEntity {
            scope,
            entity,
            name,
            ..
        } => (4, [scope, entity, name]),
        DebugKind::Subrange {
            count,
            lower_bound,
            upper_bound,
            ..
        }
        | DebugKind::GenericSubrange {
            count,
            lower_bound,
            upper_bound,
            ..
        } => (4, [count, lower_bound, upper_bound]),
        DebugKind::CommonBlock {
            scope,
            declaration,
            name,
            ..
        } => (4, [scope, declaration, name]),
        DebugKind::ObjCProperty {
            name, file, getter, ..
        } => (4, [name, file, getter]),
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

pub(crate) fn is_first_class_type(module: &Module, ty: TypeId) -> bool {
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

/// `Type::isTokenLikeTy`.
fn is_token_like(module: &Module, ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Token => true,
        Type::Target { name, .. } => &**name == "amdgpu.stridemark",
        _ => false,
    }
}

/// `Value::MaximumAlignment`, in bytes.
const MAXIMUM_ALIGNMENT: u64 = 1 << 29;

/// The calling-convention and ABI-alignment checks of `visitCallBase`.
fn verify_call_abi(
    module: &Module,
    func_id: FuncId,
    inst_id: InstId,
    data: &CallData,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) {
    if !is_callable_cc(data.calling_conv) {
        let mut error = Error::verify("calling convention does not permit calls");
        push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
        errors.push(error);
    }
    let is_intrinsic = match data.callee.kind() {
        OperandKind::Function(id) => module
            .functions
            .try_get(id)
            .is_some_and(|function| module.name(function.name).starts_with("llvm.")),
        _ => false,
    };
    if is_intrinsic {
        return;
    }
    let Type::Function { ret, params, .. } = module.types.get(data.fn_ty) else {
        return;
    };
    // Every call of one function type gets the same verdict.
    let over_aligned = match checked.call_abi(data.fn_ty) {
        Some(cached) => cached,
        None => {
            let verdict = std::iter::once(*ret)
                .chain(params.iter().copied())
                .any(|ty| module.is_sized_type(ty) && module.abi_alignment(ty) > MAXIMUM_ALIGNMENT);
            checked.record_call_abi(data.fn_ty, verdict);
            verdict
        }
    };
    if !over_aligned {
        return;
    }
    let mut check = |ty: TypeId, message: &str| {
        if module.is_sized_type(ty) && module.abi_alignment(ty) > MAXIMUM_ALIGNMENT {
            let mut error = Error::verify(format!(
                "Incorrect alignment of {message} to called function!"
            ));
            push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
            errors.push(error);
        }
    };
    check(*ret, "return type");
    for param in params {
        check(*param, "argument passed");
    }
}

/// `isCallableCC`.
fn is_callable_cc(cc: u32) -> bool {
    !matches!(
        cc,
        71 | 76 | 87 | 88 | 89 | 90 | 91 | 93 | 95 | 96 | 104 | 105 | 124 | 128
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
pub(crate) fn primitive_scalar_bits(module: &Module, scalar: TypeId) -> u32 {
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

/// `GetElementPtrInst::getIndexedType`: the indices step through the type.
pub(crate) fn gep_indices_are_valid(
    module: &Module,
    source_ty: TypeId,
    ptr_ty: TypeId,
    indices: &[GepIndex],
) -> bool {
    let mut errors = Vec::new();
    verify_gep(module, None, source_ty, ptr_ty, indices, &mut errors);
    errors.is_empty()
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
    if !module.is_sized_type(source_ty) {
        errors.push(Error::verify("GEP into unsized type!"));
        return;
    }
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

/// The type of the value an instruction defines, if it defines one.
fn instruction_result_ty(function: &Function, inst_id: InstId) -> Option<TypeId> {
    function.inst_result(inst_id).and_then(|local| {
        function
            .locals
            .get(local as usize)
            .map(|_| function.local_type(local))
    })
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

/// Verifier::visitInstruction on a call: a function may return an opaque
/// struct, but no instruction can have its value.
fn verify_call_result(module: &Module, data: &CallData, errors: &mut Vec<VerifyError>) {
    if module.types.is_valid(data.ret_ty)
        && matches!(module.types.get(data.ret_ty), Type::Struct { .. })
        && module.types.is_opaque(data.ret_ty)
    {
        errors.push(Error::verify("Instruction returns a non-scalar type!"));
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

pub(crate) fn signed_constant_value(module: &Module, operand: Operand) -> Option<i128> {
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

fn verify_function(
    module: &Module,
    func_id: FuncId,
    function: &Function,
    ret: crate::ty::TypeId,
    predecessors: &Predecessors,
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
                        let mut error = Error::verify("EH pad cannot be in entry block.");
                        push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                        errors.push(error);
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
                let mut error = Error::verify("Terminator found in the middle of a basic block!");
                push_dumps(&mut error, &[Dump::Block(func_id, block_id)]);
                errors.push(error);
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
                func_id,
                function,
                block_id,
                inst_id,
                inst,
                function.inst_result(inst_id),
                ret,
                checked,
                errors,
            );
            if errors.len() > before {
                limit_instruction_errors(errors, before, &inst.kind);
                for error in &mut errors[before..] {
                    mark_instruction_dump(error, func_id, function, inst_id);
                }
            }
            if let InstKind::Phi { incoming, .. } = &inst.kind {
                verify_phi_predecessors(
                    module,
                    (func_id, block_id, inst_id),
                    incoming,
                    predecessors,
                    &mut equivalent_constants,
                    &mut zero_constants,
                    errors,
                );
            }
        }
    }
}

/// The blocks that each block of a function can be reached from: one entry for
/// each edge, in the order of the blocks.
struct Predecessors {
    /// Where the list of each block ends in `sources`. It starts where the
    /// one before it ends.
    ends: Vec<usize>,
    sources: Vec<BlockId>,
}

impl Predecessors {
    fn of(function: &Function) -> Self {
        let mut ends = vec![0; function.blocks.len()];
        for_each_edge(function, |dest, _| {
            if let Some(count) = ends.get_mut(dest.index()) {
                *count += 1;
            }
        });
        let mut edges = 0;
        for end in &mut ends {
            edges += core::mem::replace(end, edges);
        }
        // Each edge moves the end of its list from the start to the end.
        let mut sources = vec![BlockId::from_raw(0); edges];
        for_each_edge(function, |dest, source| {
            if let Some(end) = ends.get_mut(dest.index()) {
                sources[*end] = source;
                *end += 1;
            }
        });
        Self { ends, sources }
    }

    fn get(&self, block: BlockId) -> &[BlockId] {
        let index = block.index();
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.sources[start..self.ends[index]]
    }
}

/// Calls `visit` with the destination and the source of every edge between
/// blocks.
fn for_each_edge(function: &Function, mut visit: impl FnMut(BlockId, BlockId)) {
    for (source, block) in function.blocks.iter() {
        let Some(inst_id) = block.insts.last().copied() else {
            continue;
        };
        let mut add = |dest: BlockId| visit(dest, source);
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
}

fn verify_phi_predecessors(
    module: &Module,
    (func, block, inst): (FuncId, BlockId, InstId),
    incoming: &[(Operand, crate::function::BlockId)],
    predecessors: &Predecessors,
    equivalent_constants: &mut FastHashMap<
        (crate::constant::ConstId, crate::constant::ConstId),
        bool,
    >,
    zero_constants: &mut FastHashMap<crate::constant::ConstId, bool>,
    errors: &mut Vec<VerifyError>,
) {
    let expected = predecessors.get(block);
    let mut values: Vec<_> = incoming
        .iter()
        .map(|(value, block)| (*block, *value))
        .collect();
    if values.len() != expected.len() {
        let mut error = Error::verify(
            "PHINode should have one entry for each predecessor of its parent basic block!",
        );
        push_dumps(&mut error, &[Dump::Inst(func, inst, None)]);
        errors.push(error);
        return;
    }
    values.sort_unstable_by_key(|(block, _)| *block);

    let mut mismatch = false;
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
fn verify_musttail_call(
    module: &Module,
    func_id: FuncId,
    function: &Function,
    block_id: BlockId,
    inst_id: InstId,
    data: &CallData,
    errors: &mut Vec<VerifyError>,
) {
    let fail = |message: &str, errors: &mut Vec<VerifyError>| {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
        errors.push(error);
    };
    if let OperandKind::Const(callee) = data.callee.kind()
        && matches!(
            module
                .constants
                .try_get(callee)
                .map(|constant| &constant.kind),
            Some(ConstKind::InlineAsm(_))
        )
    {
        fail("cannot use musttail call with inline asm", errors);
    }
    let Type::Function {
        ret: caller_ret,
        params: caller_params,
        varargs: caller_varargs,
    } = module.types.get(function.ty)
    else {
        return;
    };
    let Type::Function {
        ret: callee_ret,
        params: callee_params,
        varargs: callee_varargs,
    } = module.types.get(data.fn_ty)
    else {
        return;
    };
    let fail = |message: &str, errors: &mut Vec<VerifyError>| {
        let mut error = Error::verify(message);
        push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
        errors.push(error);
    };
    if caller_varargs != callee_varargs {
        fail(
            "cannot guarantee tail call due to mismatched varargs",
            errors,
        );
    }
    if caller_ret != callee_ret {
        fail(
            "cannot guarantee tail call due to mismatched return types",
            errors,
        );
    }
    if function.calling_conv != data.calling_conv {
        fail(
            "cannot guarantee tail call due to mismatched calling conv",
            errors,
        );
    }
    let next = function.blocks[block_id]
        .insts
        .iter()
        .position(|&id| id == inst_id)
        .and_then(|index| function.blocks[block_id].insts.get(index + 1).copied());
    let ret = next.and_then(|next| match function.insts[next].kind {
        InstKind::Ret { value } => Some(value),
        _ => None,
    });
    let Some(ret) = ret else {
        fail("musttail call must precede a ret", errors);
        return;
    };
    let result = function.inst_result(inst_id);
    let returns_call = match ret {
        None => true,
        Some(value) => match (value.kind(), result) {
            (OperandKind::Local(local), Some(result)) => local == result,
            (OperandKind::Const(id), _) => matches!(
                module.constants.try_get(id).map(|constant| &constant.kind),
                Some(ConstKind::Undef)
            ),
            _ => false,
        },
    };
    if !returns_call {
        fail("musttail call result must be returned", errors);
    }
    // tailcc and swifttailcc have their own rules: only the ABI attributes are
    // checked, the callee may add parameters (swiftasync), and varargs are
    // refused.
    if matches!(data.calling_conv, 18 | 20) {
        let cc = if data.calling_conv == 18 {
            "tailcc"
        } else {
            "swifttailcc"
        };
        for index in 0..caller_params.len() {
            fail_tail_cc_attributes(function.param_attrs(index), cc, "caller", errors);
        }
        for index in 0..callee_params.len() {
            let attrs = data
                .arg_attrs
                .get(index)
                .map(|attrs| attrs.as_slice())
                .unwrap_or_default();
            fail_tail_cc_attributes(attrs, cc, "callee", errors);
        }
        if *caller_varargs {
            errors.push(Error::verify(format!(
                "cannot guarantee {cc} tail call for varargs function"
            )));
        }
        return;
    }
    let intrinsic = match data.callee.kind() {
        OperandKind::Function(id) => module
            .functions
            .try_get(id)
            .and_then(|function| Intrinsic::lookup(module.name(function.name))),
        _ => None,
    };
    if intrinsic.is_none() {
        if caller_params.len() != callee_params.len() {
            fail(
                "cannot guarantee tail call due to mismatched parameter counts",
                errors,
            );
        }
        for (index, (caller, callee)) in caller_params.iter().zip(callee_params).enumerate() {
            if caller != callee {
                fail(
                    "cannot guarantee tail call due to mismatched parameter types",
                    errors,
                );
                break;
            }
            let caller_abi = abi_attributes(function.param_attrs(index));
            let callee_abi = abi_attributes(
                data.arg_attrs
                    .get(index)
                    .map(|attrs| attrs.as_slice())
                    .unwrap_or_default(),
            );
            if caller_abi != callee_abi {
                let mut error = Error::verify(
                    "cannot guarantee tail call due to mismatched ABI impacting function attributes",
                );
                push_dumps(
                    &mut error,
                    &[Dump::Inst(func_id, inst_id, Some(index as u32))],
                );
                errors.push(error);
            }
        }
    }
}

/// `Verifier::verifyTailCCMustTailAttrs`: these ABI attributes have no place in
/// a `tailcc` or `swifttailcc` musttail call.
fn fail_tail_cc_attributes(
    attrs: &[crate::inst::Attribute],
    cc: &str,
    role: &str,
    errors: &mut Vec<VerifyError>,
) {
    const FORBIDDEN: [&str; 5] = ["inalloca", "inreg", "swifterror", "preallocated", "byref"];
    let abi = abi_attributes(attrs);
    for name in FORBIDDEN {
        if abi.iter().any(|attr| attr.split('(').next() == Some(name)) {
            errors.push(Error::verify(format!(
                "{name} attribute not allowed in {cc} musttail {role}"
            )));
        }
    }
}

fn abi_attributes(attrs: &[crate::inst::Attribute]) -> Vec<String> {
    const NAMES: [&str; 9] = [
        "sret",
        "byval",
        "inalloca",
        "inreg",
        "swiftself",
        "swiftasync",
        "swifterror",
        "preallocated",
        "byref",
    ];
    let mut out = Vec::new();
    let mut alignments = Vec::new();
    for attr in attrs {
        let words: Vec<&str> = attr.0.split_whitespace().collect();
        for (index, word) in words.iter().enumerate() {
            let name = word.split('(').next().unwrap_or(word);
            if NAMES.contains(&name) {
                out.push((*word).to_string());
            } else if name == "align" {
                alignments.push(words[index..].join(" "));
            }
        }
    }
    // `align` is ABI-affecting only together with `byval` or `byref`.
    let by_address = out
        .iter()
        .any(|word| matches!(word.split('(').next(), Some("byval" | "byref")));
    if by_address {
        out.extend(alignments);
    }
    out.sort();
    out
}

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
        let element_type = data
            .arg_attrs
            .get(arg_no)
            .is_some_and(|attrs| checked.facts(module, attrs).has(ELEMENTTYPE));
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
    func_id: FuncId,
    function: &Function,
    block_id: BlockId,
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
            if checked.logical_pointer_required(module) {
                let mut error = Error::verify("Non-logical alloca disallowed for this module.");
                push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                errors.push(error);
            }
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
            if !module.is_sized_type(*ty) {
                errors.push(Error::verify("loading unsized types is not allowed"));
            }
            if ordering.is_atomic() {
                if align.is_none() {
                    errors.push(Error::verify("atomic load requires an explicit alignment"));
                }
                if !ordering.is_load_valid() {
                    errors.push(Error::verify("Load cannot have Release ordering"));
                }
                if !atomic_memory_type_ok(module, *ty) {
                    let message = "atomic load operand must have integer, byte, pointer, \
                                   floating point, or vector type!";
                    errors.push(with_type(message, *ty));
                } else {
                    errors.extend(atomic_size_error(module, *ty));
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
            if !module.is_sized_type(value.ty) {
                errors.push(Error::verify("storing unsized types is not allowed"));
            }
            if ordering.is_atomic() {
                if align.is_none() {
                    errors.push(Error::verify("atomic store requires an explicit alignment"));
                }
                if !ordering.is_store_valid() {
                    errors.push(Error::verify("Store cannot have Acquire ordering"));
                }
                if !atomic_memory_type_ok(module, value.ty) {
                    let message = "atomic store operand must have integer, byte, pointer, \
                                   floating point, or vector type!";
                    errors.push(with_type(message, value.ty));
                } else {
                    errors.extend(atomic_size_error(module, value.ty));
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
                errors.push(Error::verify("atomicrmw instructions cannot be unordered."));
            }
            let (scalar, scalable) = scalar_and_scalable(module, value.ty);
            if scalable {
                errors.push(Error::verify("atomicrmw operand may not be scalable"));
            }
            let scalar_type = module.types.get(scalar);
            let (valid, wanted) = if *op == AtomicRmwOp::Xchg {
                (
                    matches!(
                        scalar_type,
                        Type::Int(_) | Type::Float(_) | Type::Pointer(_)
                    ),
                    "be an integer type, a floating-point type, a pointer type, or a fixed \
                     vector of any of these types!",
                )
            } else if op.is_float() {
                (
                    matches!(scalar_type, Type::Float(_)),
                    "have floating-point or fixed vector of floating-point type!",
                )
            } else {
                (
                    matches!(scalar_type, Type::Int(_)),
                    "have integer or fixed vector of integer type!",
                )
            };
            if *elementwise && *ordering == AtomicOrdering::SequentiallyConsistent {
                errors.push(Error::verify(
                    "atomicrmw elementwise cannot be sequentially consistent.",
                ));
            } else if *elementwise && scalar == value.ty {
                errors.push(Error::verify(
                    "atomicrmw elementwise operand must have fixed vector type!",
                ));
            } else if !valid {
                errors.push(Error::verify(format!(
                    "atomicrmw {} operand must {wanted}",
                    op.as_str()
                )));
            } else if !scalable {
                let element = elementwise.then(|| atomic_size_error(module, scalar));
                errors.extend(
                    element
                        .flatten()
                        .or_else(|| atomic_size_error(module, value.ty)),
                );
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
                let message = "cmpxchg operand must have integer or pointer type";
                errors.push(with_type(message, cmp.ty));
            } else {
                errors.extend(atomic_size_error(module, cmp.ty));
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
            if checked.logical_pointer_required(module) {
                let mut error =
                    Error::verify("Non-logical getelementptr disallowed for this module.");
                push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                errors.push(error);
            }
            check_operand(module, function, *ptr, errors, "getelementptr pointer");
            for index in indices {
                check_operand(module, function, index.value, errors, "getelementptr index");
            }
            verify_gep(module, result_ty, *source_ty, ptr.ty, indices, errors);
        }
        InstKind::Call { tail, data } => {
            if *tail == TailKind::MustTail {
                verify_musttail_call(module, func_id, function, block_id, inst_id, data, errors);
            }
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
            if verify_call_signature(module, data, result_ty, errors) {
                let call = Call {
                    caller: function,
                    data,
                    tail: *tail,
                };
                if verify_call_attributes(module, &call, checked, errors) {
                    // visitCallBase ends at its first failed check.
                    if let Some(error) = call_value_error(module, data) {
                        errors.push(error);
                    } else {
                        verify_masked_memory_alignment(module, data, errors);
                        verify_call_abi(module, func_id, inst_id, data, checked, errors);
                        verify_intrinsic_call(module, func_id, inst_id, data, checked, errors);
                        verify_inline_asm_call(module, function, inst_id, inst, checked, errors);
                        verify_call_result(module, data, errors);
                    }
                }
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
            verify_inline_asm_call(module, function, inst_id, inst, checked, errors);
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
                let call = Call {
                    caller: function,
                    data,
                    tail: TailKind::None,
                };
                if verify_call_attributes(module, &call, checked, errors) {
                    // visitCallBase ends at its first failed check.
                    if let Some(error) = call_value_error(module, data) {
                        errors.push(error);
                    } else {
                        verify_call_abi(module, func_id, inst_id, data, checked, errors);
                        verify_intrinsic_call(module, func_id, inst_id, data, checked, errors);
                        verify_inline_asm_call(module, function, inst_id, inst, checked, errors);
                        verify_call_result(module, data, errors);
                    }
                }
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
            if function.personality().is_none() {
                let mut error =
                    Error::verify("ResumeInst needs to be in a function with a personality.");
                push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                errors.push(error);
            }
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
            if !token_is_pad(function, *catch_pad, true) {
                let mut error = Error::verify("CatchReturnInst needs to be provided a CatchPad");
                push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                errors.push(error);
            }
            check_block(function, *successor, errors, "catchret successor");
        }
        InstKind::CleanupRet {
            cleanup_pad,
            unwind_dest,
        } => {
            check_token_operand(module, function, *cleanup_pad, errors, "cleanupret operand");
            if !token_is_pad(function, *cleanup_pad, false) {
                let mut error =
                    Error::verify("CleanupReturnInst needs to be provided a CleanupPad");
                push_dumps(&mut error, &[Dump::Inst(func_id, inst_id, None)]);
                errors.push(error);
            }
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
            if let Some(ty) = result_ty {
                if is_token_like(module, ty) {
                    errors.push(Error::verify("PHI nodes cannot have token type!"));
                } else if !is_first_class_type(module, ty) {
                    errors.push(Error::verify("phi node must have first class type"));
                }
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
            let mut seen = HashSet::with_capacity(cases.len());
            for (case, block) in cases {
                let key = switch_case_key(module, *case);
                let message = if key.is_none() {
                    "Case value is not a constant integer."
                } else if module.constant(*case).ty != value.ty {
                    "Switch constants must all be same type as switch value!"
                } else if !seen.insert(key) {
                    "Duplicate integer as switch case"
                } else {
                    ""
                };
                if !message.is_empty() {
                    errors.push(Error::verify(message));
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

fn token_is_pad(function: &Function, operand: Operand, catch: bool) -> bool {
    let OperandKind::Local(id) = operand.kind() else {
        return false;
    };
    let Some(definition) = function.local(id).def() else {
        return false;
    };
    match function.insts[definition].kind {
        InstKind::CatchPad { .. } => catch,
        InstKind::CleanupPad { .. } => !catch,
        _ => false,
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

/// `Verifier::checkAtomicMemAccessSize`.
fn atomic_size_error(module: &Module, ty: TypeId) -> Option<VerifyError> {
    let bits = module.type_bit_width(ty).unwrap_or(0);
    let message = if bits < 8 {
        "atomic memory access' size must be byte-sized"
    } else if !bits.is_power_of_two() {
        "atomic memory access' operand must have a power-of-two size"
    } else {
        return None;
    };
    Some(with_type(message, ty))
}

/// An error that C++ reports with a type and then the instruction, on the same
/// line.
fn with_type(message: &str, ty: TypeId) -> VerifyError {
    let mut error = Error::verify(message);
    // Its text can be long, and many messages can have the same type.
    error.notes.push(format!("{TYPE_MARK}{ty}"));
    error
}

fn atomic_memory_type_ok(module: &Module, ty: TypeId) -> bool {
    let (scalar, _) = scalar_and_scalable(module, ty);
    matches!(
        module.types.get(scalar),
        Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_)
    )
}

fn cmpxchg_type_ok(module: &Module, ty: TypeId) -> bool {
    !matches!(module.types.get(ty), Type::Vector { .. })
        && matches!(module.types.get(ty), Type::Int(_) | Type::Pointer(_))
}
