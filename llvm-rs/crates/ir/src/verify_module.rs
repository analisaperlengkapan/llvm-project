//! The module-level metadata that `Verifier::visitModuleFlags`,
//! `visitModuleIdents`, `visitModuleCommandLines` and
//! `visitModuleRawSections` check.

use llvm_rust_support::{Error, FastHashMap};

use crate::constant::ConstKind;
use crate::function::FuncId;
use crate::module::{Metadata, MetadataId, MetadataOperand, Module};
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, push_dumps};

/// Verifies the named metadata that has its own rules, after the generic
/// checks of every named metadata node.
pub(crate) fn verify_module_metadata(module: &Module, errors: &mut Vec<VerifyError>) {
    verify_module_flags(module, errors);
    verify_single_string_entries(module, "llvm.ident", errors);
    verify_single_string_entries(module, "llvm.commandline", errors);
    verify_raw_sections(module, errors);
    verify_errno_tbaa(module, errors);
}

/// `Verifier::visitModuleErrnoTBAA`: the root is a struct tag, checked for
/// the malformed base and access-type operands that llvm-as reports.
fn verify_errno_tbaa(module: &Module, errors: &mut Vec<VerifyError>) {
    let Some(index) = module
        .named_metadata
        .iter()
        .position(|(symbol, _)| module.name(*symbol) == "llvm.errno.tbaa")
    else {
        return;
    };
    let roots = &module.named_metadata[index].1;
    if roots.is_empty() {
        let mut error = Error::verify("llvm.errno.tbaa must have at least one operand");
        push_dumps(&mut error, &[Dump::NamedMetadata(index as u32)]);
        errors.push(error);
        return;
    }
    for root in roots {
        let Some(operands) = node_operands(module, *root) else {
            continue;
        };
        if operands.len() > 1
            && operand_node(module, &operands[0]).is_some()
            && operand_node(module, &operands[1]).is_none()
        {
            let mut error = Error::verify(
                "Malformed struct tag metadata: base and access-type should be non-null and point to Metadata nodes",
            );
            push_dumps(&mut error, &[Dump::Metadata(*root)]);
            errors.push(error);
        }
    }
}

/// The roots of the named metadata `name`, if the module has it.
fn named_roots<'a>(module: &'a Module, name: &str) -> Option<&'a [MetadataId]> {
    module
        .named_metadata
        .iter()
        .find(|(symbol, _)| module.name(*symbol) == name)
        .map(|(_, roots)| roots.as_slice())
}

/// The operands of `id` when it is a metadata node.
fn node_operands(module: &Module, id: MetadataId) -> Option<&[MetadataOperand]> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => Some(operands),
        _ => None,
    }
}

fn operand_id(operand: &MetadataOperand) -> Option<MetadataId> {
    match operand {
        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
        MetadataOperand::Null => None,
    }
}

/// The bytes of an `MDString` operand.
fn operand_string<'a>(module: &'a Module, operand: &MetadataOperand) -> Option<&'a [u8]> {
    match module.metadata(operand_id(operand)?) {
        Metadata::String(text) => Some(text.as_ref()),
        _ => None,
    }
}

/// The bit width and value of a `ConstantInt` operand.
fn operand_integer(module: &Module, operand: &MetadataOperand) -> Option<(u32, u128)> {
    let Metadata::Value { ty, value } = module.metadata(operand_id(operand)?) else {
        return None;
    };
    let bits = module.types.get(*ty).int_bits()?;
    match &module.constant(*value).kind {
        ConstKind::Int(value) => Some((bits, *value)),
        _ => None,
    }
}

/// The node that an operand holds, for `dyn_cast_or_null<MDNode>`.
fn operand_node(module: &Module, operand: &MetadataOperand) -> Option<MetadataId> {
    let id = operand_id(operand)?;
    module.metadata(id).is_node().then_some(id)
}

/// The function that a `ConstantAsMetadata` operand holds after
/// `stripPointerCasts`.
fn operand_function(module: &Module, operand: &MetadataOperand) -> Option<FuncId> {
    let Metadata::Value { value, .. } = module.metadata(operand_id(operand)?) else {
        return None;
    };
    match crate::verify_globals::strip_pointer_casts(module, OperandKind::Const(*value)) {
        OperandKind::Function(function) => Some(function),
        _ => None,
    }
}

/// An integer in two's complement, as `APInt` reads it.
fn signed_value(bits: u32, value: u128) -> i128 {
    if bits == 0 || bits >= 128 {
        return value as i128;
    }
    let sign = 1u128 << (bits - 1);
    if value & sign == 0 {
        value as i128
    } else {
        (value | !((1u128 << bits) - 1)) as i128
    }
}

fn fail(errors: &mut Vec<VerifyError>, message: impl Into<String>, dump: Option<MetadataId>) {
    let mut error = Error::verify(message);
    if let Some(id) = dump {
        push_dumps(&mut error, &[Dump::Metadata(id)]);
    }
    errors.push(error);
}

/// The integer value of the module flag `name`, as `Module::getModuleFlag`.
pub(crate) fn module_flag_value(module: &Module, name: &str) -> Option<u128> {
    let roots = named_roots(module, "llvm.module.flags")?;
    for &root in roots {
        let Some(operands) = node_operands(module, root) else {
            continue;
        };
        if operands.len() == 3
            && operand_string(module, &operands[1]) == Some(name.as_bytes())
            && let Some((_, value)) = operand_integer(module, &operands[2])
        {
            return Some(value);
        }
    }
    None
}

/// `Verifier::visitModuleFlags`.
fn verify_module_flags(module: &Module, errors: &mut Vec<VerifyError>) {
    let Some(roots) = named_roots(module, "llvm.module.flags") else {
        return;
    };

    let mut seen = FastHashMap::default();
    let mut requirements = Vec::new();
    let mut pauth_platform = None;
    let mut pauth_version = None;
    let mut init_fini = None;
    let mut init_fini_addr = None;

    for &root in roots {
        let Some(operands) = node_operands(module, root) else {
            continue;
        };
        visit_module_flag(module, root, operands, &mut seen, &mut requirements, errors);
        if operands.len() != 3 {
            continue;
        }
        let Some(name) = operand_string(module, &operands[1]) else {
            continue;
        };
        let value: Option<(&mut Option<u64>, &[u8])> = match name {
            b"aarch64-elf-pauthabi-platform" => Some((&mut pauth_platform, name)),
            b"aarch64-elf-pauthabi-version" => Some((&mut pauth_version, name)),
            b"ptrauth-init-fini" => Some((&mut init_fini, name)),
            b"ptrauth-init-fini-address-discrimination" => Some((&mut init_fini_addr, name)),
            _ => None,
        };
        if let Some((slot, name)) = value {
            match operand_integer(module, &operands[2]) {
                Some((_, value)) => *slot = Some(value as u64),
                None => fail(
                    errors,
                    format!(
                        "{}: module flag expects integer value",
                        String::from_utf8_lossy(name)
                    ),
                    None,
                ),
            }
        }
    }

    let init_fini = init_fini.unwrap_or(0);
    let init_fini_addr = init_fini_addr.unwrap_or(0);
    if !matches!(init_fini, 0 | 1) {
        fail(errors, "ptrauth-init-fini must be 0 or 1", None);
        return;
    }
    if !matches!(init_fini_addr, 0 | 1) {
        fail(
            errors,
            "ptrauth-init-fini-address-discrimination must be 0 or 1, if set",
            None,
        );
        return;
    }
    if init_fini_addr != 0 && init_fini == 0 {
        fail(
            errors,
            "ptrauth-init-fini-address-discrimination module flag requires ptrauth-init-fini",
            None,
        );
        return;
    }
    if pauth_platform.is_some() != pauth_version.is_some() {
        fail(
            errors,
            "either both or no 'aarch64-elf-pauthabi-platform' and \
             'aarch64-elf-pauthabi-version' module flags must be present",
            None,
        );
    }

    for (name, flag, value) in requirements {
        let Some(&op) = seen.get(&name) else {
            fail(
                errors,
                "invalid requirement on flag, flag is not present in module",
                Some(flag),
            );
            continue;
        };
        let same = node_operands(module, op)
            .and_then(|operands| operands.get(2))
            .is_some_and(|held| same_metadata(held, &value));
        if !same {
            fail(
                errors,
                "invalid requirement on flag, flag does not have the required value",
                Some(flag),
            );
        }
    }
}

/// Whether two operands name the same metadata, as C++ compares pointers.
fn same_metadata(left: &MetadataOperand, right: &MetadataOperand) -> bool {
    match (operand_id(left), operand_id(right)) {
        (Some(left), Some(right)) => left == right,
        (None, None) => true,
        _ => false,
    }
}

/// `Verifier::visitModuleFlag`. Like C++'s `Check`, it stops at the first
/// failed check of the flag.
fn visit_module_flag(
    module: &Module,
    op: MetadataId,
    operands: &[MetadataOperand],
    seen: &mut FastHashMap<Vec<u8>, MetadataId>,
    requirements: &mut Vec<(Vec<u8>, MetadataId, MetadataOperand)>,
    errors: &mut Vec<VerifyError>,
) {
    if operands.len() != 3 {
        fail(
            errors,
            "incorrect number of operands in module flag",
            Some(op),
        );
        return;
    }
    let behavior = match operand_integer(module, &operands[0]) {
        Some((_, value)) if (1..=8).contains(&value) => value as u8,
        Some(_) => {
            fail(
                errors,
                "invalid behavior operand in module flag (unexpected constant)",
                operand_id(&operands[0]),
            );
            return;
        }
        None => {
            fail(
                errors,
                "invalid behavior operand in module flag (expected constant integer)",
                operand_id(&operands[0]),
            );
            return;
        }
    };
    let Some(name) = operand_string(module, &operands[1]) else {
        fail(
            errors,
            "invalid ID operand in module flag (expected metadata string)",
            operand_id(&operands[1]),
        );
        return;
    };
    let name = name.to_vec();
    let id_dump = operand_id(&operands[1]);

    match behavior {
        8 => {
            let nonnegative = operand_integer(module, &operands[2])
                .is_some_and(|(bits, value)| signed_value(bits, value) >= 0);
            if !nonnegative {
                fail(
                    errors,
                    "invalid value for 'min' module flag (expected constant non-negative integer)",
                    operand_id(&operands[2]),
                );
                return;
            }
        }
        7 => {
            if operand_integer(module, &operands[2]).is_none() {
                fail(
                    errors,
                    "invalid value for 'max' module flag (expected constant integer)",
                    operand_id(&operands[2]),
                );
                return;
            }
        }
        3 => {
            let pair = operand_node(module, &operands[2])
                .and_then(|id| node_operands(module, id))
                .filter(|operands| operands.len() == 2);
            let Some(pair_operands) = pair else {
                fail(
                    errors,
                    "invalid value for 'require' module flag (expected metadata pair)",
                    operand_id(&operands[2]),
                );
                return;
            };
            if !operand_is_string(module, &pair_operands[0]) {
                fail(
                    errors,
                    "invalid value for 'require' module flag \
                     (first value operand should be a string)",
                    operand_id(&pair_operands[0]),
                );
                return;
            }
            let flag = operand_id(&pair_operands[0]).expect("a string has an entry");
            let required = operand_string(module, &pair_operands[0])
                .expect("a string has bytes")
                .to_vec();
            requirements.push((required, flag, pair_operands[1].clone()));
        }
        5 | 6 if operand_node(module, &operands[2]).is_none() => {
            fail(
                errors,
                "invalid value for 'append'-type module flag (expected a metadata node)",
                operand_id(&operands[2]),
            );
            return;
        }
        _ => {}
    }

    if behavior != 3 && seen.insert(name.clone(), op).is_some() {
        fail(
            errors,
            "module flag identifiers must be unique (or of 'require' type)",
            id_dump,
        );
        return;
    }

    let whole = Some(op);
    match name.as_slice() {
        b"wchar_size" => {
            let positive = operand_integer(module, &operands[2])
                .is_some_and(|(bits, value)| signed_value(bits, value) > 0);
            if !positive {
                fail(
                    errors,
                    "wchar_size metadata requires constant positive integer argument",
                    None,
                );
            }
            return;
        }
        b"long-double-type" => {
            if behavior != 1 {
                fail(
                    errors,
                    "long-double-type module flag must use 'error' merge behavior",
                    whole,
                );
                return;
            }
            let Some(value) = operand_string(module, &operands[2]) else {
                fail(
                    errors,
                    "long-double-type metadata requires a string argument",
                    None,
                );
                return;
            };
            if !matches!(
                value,
                b"float" | b"double" | b"x86_fp80" | b"fp128" | b"ppc_fp128"
            ) {
                fail(errors, "invalid long-double-type metadata value", whole);
            }
            return;
        }
        b"float-abi" => {
            if behavior != 1 {
                fail(
                    errors,
                    "float-abi module flag must use 'error' merge behavior",
                    whole,
                );
                return;
            }
            let Some(value) = operand_string(module, &operands[2]) else {
                fail(
                    errors,
                    "float-abi metadata requires a string argument",
                    None,
                );
                return;
            };
            if !matches!(value, b"soft" | b"hard") {
                fail(errors, "invalid float-abi metadata value", whole);
            }
            return;
        }
        b"thread-model" => {
            if behavior != 1 {
                fail(
                    errors,
                    "thread-model module flag must use 'error' merge behavior",
                    whole,
                );
                return;
            }
            let Some(value) = operand_string(module, &operands[2]) else {
                fail(
                    errors,
                    "thread-model metadata requires a string argument",
                    None,
                );
                return;
            };
            if !matches!(value, b"posix" | b"single") {
                fail(errors, "invalid thread-model metadata value", whole);
            }
            return;
        }
        b"target-abi" => {
            let nonempty = operand_string(module, &operands[2]).is_some_and(|v| !v.is_empty());
            if !nonempty {
                fail(
                    errors,
                    "target-abi metadata requires a non-empty string argument",
                    whole,
                );
            }
            return;
        }
        b"exception-model" => {
            if behavior != 1 {
                fail(
                    errors,
                    "exception-model module flag must use 'error' merge behavior",
                    whole,
                );
                return;
            }
            let Some(value) = operand_string(module, &operands[2]) else {
                fail(
                    errors,
                    "exception-model metadata requires a string argument",
                    None,
                );
                return;
            };
            if !matches!(
                value,
                b"none" | b"dwarf" | b"sjlj" | b"arm" | b"wineh" | b"wasm" | b"emscripten"
            ) {
                fail(errors, "invalid exception-model metadata value", whole);
            }
            return;
        }
        b"debugger-tuning" => {
            let nonempty = operand_string(module, &operands[2]).is_some_and(|v| !v.is_empty());
            if !nonempty {
                fail(
                    errors,
                    "debugger-tuning metadata requires a non-empty string argument",
                    whole,
                );
            }
            return;
        }
        b"Linker Options" => {
            if named_roots(module, "llvm.linker.options").is_none() {
                fail(
                    errors,
                    "'Linker Options' named metadata no longer supported",
                    None,
                );
            }
            return;
        }
        b"SemanticInterposition" => {
            if operand_integer(module, &operands[2]).is_none() {
                fail(
                    errors,
                    "SemanticInterposition metadata requires constant integer argument",
                    None,
                );
            }
            return;
        }
        b"CG Profile" => {
            if let Some(entries) =
                operand_node(module, &operands[2]).and_then(|id| node_operands(module, id))
            {
                for entry in entries {
                    verify_cg_profile_entry(module, entry, errors);
                }
            }
            return;
        }
        _ => {}
    }

    verify_amdgpu_module_flag(module, &name, behavior, operands, errors);
}

/// Whether an operand is an `MDString`.
fn operand_is_string(module: &Module, operand: &MetadataOperand) -> bool {
    operand_string(module, operand).is_some()
}

/// `Verifier::visitModuleFlagCGProfileEntry`.
fn verify_cg_profile_entry(
    module: &Module,
    entry: &MetadataOperand,
    errors: &mut Vec<VerifyError>,
) {
    let Some(operands) = operand_node(module, entry).and_then(|id| node_operands(module, id))
    else {
        fail(errors, "expected a MDNode triple", operand_id(entry));
        return;
    };
    if operands.len() != 3 {
        fail(errors, "expected a MDNode triple", operand_id(entry));
        return;
    }
    // C++ checks both function operands before the count, and a null one is
    // allowed.
    for operand in &operands[..2] {
        if operand_id(operand).is_none() {
            continue;
        }
        if operand_function(module, operand).is_none() {
            fail(errors, "expected a Function or null", operand_id(operand));
        }
    }
    if operand_integer(module, &operands[2]).is_none() {
        fail(
            errors,
            "expected an integer constant",
            operand_id(&operands[2]),
        );
    }
}

/// `llvm::verifyAMDGPUModuleFlag`.
fn verify_amdgpu_module_flag(
    module: &Module,
    name: &[u8],
    behavior: u8,
    operands: &[MetadataOperand],
    errors: &mut Vec<VerifyError>,
) {
    let Some(flag) = name.strip_prefix(b"amdgpu.") else {
        return;
    };
    let display = String::from_utf8_lossy(name);
    let (wanted, limit) = match flag {
        b"buffer.oob.mode" | b"tbuffer.oob.mode" => (7, 2),
        b"xnack" | b"sramecc" => (1, 1),
        _ => return,
    };
    let behavior_message = if wanted == 7 {
        format!("'{display}' module flag must use 'max' merge behaviour")
    } else {
        format!("'{display}' module flag must use 'error' merge behaviour")
    };
    if behavior != wanted {
        fail(errors, behavior_message, None);
        return;
    }
    let Some((_, value)) = operand_integer(module, &operands[2]) else {
        fail(
            errors,
            format!("'{display}' module flag must have a constant integer value"),
            None,
        );
        return;
    };
    if value > limit {
        let allowed = if limit == 2 { "0, 1, or 2" } else { "0 or 1" };
        fail(
            errors,
            format!("'{display}' module flag must be {allowed}"),
            None,
        );
    }
}

/// `visitModuleIdents` and `visitModuleCommandLines`, which take a list of
/// nodes of one string each.
fn verify_single_string_entries(module: &Module, named: &str, errors: &mut Vec<VerifyError>) {
    let Some(roots) = named_roots(module, named) else {
        return;
    };
    for &root in roots {
        let Some(operands) = node_operands(module, root) else {
            continue;
        };
        if operands.len() != 1 {
            fail(
                errors,
                format!("incorrect number of operands in {named} metadata"),
                Some(root),
            );
            return;
        }
        if !operand_is_string(module, &operands[0]) {
            fail(
                errors,
                format!(
                    "invalid value for {named} metadata entry operand\
                     (the operand should be a string)"
                ),
                operand_id(&operands[0]),
            );
            return;
        }
    }
}

/// `Verifier::visitModuleRawSections`.
fn verify_raw_sections(module: &Module, errors: &mut Vec<VerifyError>) {
    let Some(roots) = named_roots(module, "llvm.raw.sections") else {
        return;
    };
    for &root in roots {
        let Some(operands) = node_operands(module, root) else {
            continue;
        };
        if operands.len() != 4 {
            fail(
                errors,
                "llvm.raw.sections entry must have four operands",
                Some(root),
            );
            continue;
        }
        if !operand_is_string(module, &operands[0]) {
            fail(
                errors,
                "llvm.raw.sections entry operand 0 must be a string (section name)",
                Some(root),
            );
            return;
        }
        let Some((_, align)) = operand_integer(module, &operands[1]) else {
            fail(
                errors,
                "llvm.raw.sections entry operand 1 must be an integer (alignment)",
                Some(root),
            );
            return;
        };
        if align == 0 || !align.is_power_of_two() {
            fail(
                errors,
                "llvm.raw.sections entry operand 1 must be a power of two (alignment)",
                Some(root),
            );
            continue;
        }
        let Some((_, flags)) = operand_integer(module, &operands[2]) else {
            fail(
                errors,
                "llvm.raw.sections entry operand 2 must be an integer (flags)",
                Some(root),
            );
            return;
        };
        if flags != 0 {
            fail(
                errors,
                "llvm.raw.sections entry operand 2 must be zero (flags are reserved for future use)",
                Some(root),
            );
            continue;
        }
        if !operand_is_string(module, &operands[3]) {
            fail(
                errors,
                "llvm.raw.sections entry operand 3 must be a string (section data)",
                Some(root),
            );
            return;
        }
    }
}
