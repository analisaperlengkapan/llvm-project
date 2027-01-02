//! The named metadata that the verifier checks after all functions and global
//! values: `Verifier::visitModuleFlags`, `visitModuleIdents`,
//! `visitModuleCommandLines`, `visitModuleErrnoTBAA` and
//! `visitModuleRawSections`.

use std::collections::hash_map::Entry;

use llvm_rust_support::{Error, FastHashMap};

use crate::module::{MetadataId, Module};
use crate::node_operands::{
    NodeOperands, as_constant, as_integer, as_node, as_string, sign_extend,
};
use crate::ty::Type;
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, push_dumps};
use crate::verify_tbaa::TbaaChecks;

/// Verifies the named metadata that has rules of its own, after the generic
/// checks of every named metadata node.
pub(crate) fn verify_module_metadata(
    module: &Module,
    tbaa: &mut TbaaChecks,
    errors: &mut Vec<VerifyError>,
) {
    if let Some((_, roots)) = named_roots(module, "llvm.module.flags") {
        let mut flags = ModuleFlags {
            module,
            errors,
            seen: FastHashMap::default(),
            requirements: Vec::new(),
            has_linker_options: named_roots(module, "llvm.linker.options").is_some(),
        };
        flags.verify(roots);
    }
    verify_single_string_entries(module, "llvm.ident", errors);
    verify_single_string_entries(module, "llvm.commandline", errors);
    verify_errno_tbaa(module, tbaa, errors);
    verify_raw_sections(module, errors);
}

/// The named metadata `name`, if the module has it: its position and roots.
fn named_roots<'a>(module: &'a Module, name: &str) -> Option<(usize, &'a [MetadataId])> {
    module
        .named_metadata
        .iter()
        .enumerate()
        .find(|(_, (symbol, _))| module.name(*symbol) == name)
        .map(|(index, (_, roots))| (index, roots.as_slice()))
}

fn fail(errors: &mut Vec<VerifyError>, message: impl Into<String>, dump: Option<MetadataId>) {
    let mut error = Error::verify(message);
    if let Some(id) = dump {
        push_dumps(&mut error, &[Dump::Metadata(id)]);
    }
    errors.push(error);
}

/// `Module::ModFlagBehavior`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behavior {
    Error,
    /// `warning` and `override`, which accept any value.
    Any,
    Require,
    Append,
    Max,
    Min,
}

impl Behavior {
    fn from_value(value: u128) -> Option<Self> {
        Some(match value {
            1 => Self::Error,
            2 | 4 => Self::Any,
            3 => Self::Require,
            5 | 6 => Self::Append,
            7 => Self::Max,
            8 => Self::Min,
            _ => return None,
        })
    }
}

/// `Verifier::visitModuleFlags`. A module can have many flags, and a flag a
/// long name. A metadata string is there once, so its number stands for it.
struct ModuleFlags<'a> {
    module: &'a Module,
    errors: &'a mut Vec<VerifyError>,
    /// The flag with each name, but for those with `require`.
    seen: FastHashMap<MetadataId, MetadataId>,
    /// The names and values that the flags with `require` ask for.
    requirements: Vec<(MetadataId, Option<MetadataId>)>,
    has_linker_options: bool,
}

impl ModuleFlags<'_> {
    fn fail(&mut self, message: impl Into<String>, dump: Option<MetadataId>) {
        fail(self.errors, message, dump);
    }

    fn verify(&mut self, roots: &[MetadataId]) {
        let module = self.module;
        let mut platform = None;
        let mut version = None;
        let mut init_fini = None;
        let mut init_fini_address = None;
        for &root in roots {
            let Some(operands) = NodeOperands::of(module, root) else {
                continue;
            };
            self.visit(root, &operands);
            let name = as_string(module, operands.get(1)).filter(|_| operands.len() == 3);
            let (slot, name) = match name {
                Some(b"aarch64-elf-pauthabi-platform") => {
                    (&mut platform, "aarch64-elf-pauthabi-platform")
                }
                Some(b"aarch64-elf-pauthabi-version") => {
                    (&mut version, "aarch64-elf-pauthabi-version")
                }
                Some(b"ptrauth-init-fini") => (&mut init_fini, "ptrauth-init-fini"),
                Some(b"ptrauth-init-fini-address-discrimination") => (
                    &mut init_fini_address,
                    "ptrauth-init-fini-address-discrimination",
                ),
                _ => continue,
            };
            match as_integer(module, operands.get(2)) {
                Some((_, value)) => *slot = Some(value),
                None => self.fail(format!("{name}: module flag expects integer value"), None),
            }
        }

        let init_fini = init_fini.unwrap_or(0);
        let init_fini_address = init_fini_address.unwrap_or(0);
        let message = if init_fini > 1 {
            "ptrauth-init-fini must be 0 or 1"
        } else if init_fini_address > 1 {
            "ptrauth-init-fini-address-discrimination must be 0 or 1, if set"
        } else if init_fini_address != 0 && init_fini == 0 {
            "ptrauth-init-fini-address-discrimination module flag requires ptrauth-init-fini"
        } else {
            ""
        };
        if !message.is_empty() {
            self.fail(message, None);
            return;
        }
        if platform.is_some() != version.is_some() {
            self.fail(
                "either both or no 'aarch64-elf-pauthabi-platform' and \
                 'aarch64-elf-pauthabi-version' module flags must be present",
                None,
            );
        }

        for (name, value) in std::mem::take(&mut self.requirements) {
            let flag = self.seen.get(&name);
            let held = flag.and_then(|&flag| NodeOperands::of(module, flag));
            match held {
                None => self.fail(
                    "invalid requirement on flag, flag is not present in module",
                    Some(name),
                ),
                Some(held) if held.get(2) != value => self.fail(
                    "invalid requirement on flag, flag does not have the required value",
                    Some(name),
                ),
                Some(_) => {}
            }
        }
    }

    /// `Verifier::visitModuleFlag`. Like C++'s `Check`, it stops at the first
    /// failed check of the flag.
    fn visit(&mut self, flag: MetadataId, operands: &NodeOperands<'_>) {
        let module = self.module;
        if operands.len() != 3 {
            self.fail("incorrect number of operands in module flag", Some(flag));
            return;
        }
        let behavior = as_integer(module, operands.get(0));
        let Some(behavior) = behavior.map(|(_, value)| Behavior::from_value(value)) else {
            self.fail(
                "invalid behavior operand in module flag (expected constant integer)",
                operands.get(0),
            );
            return;
        };
        let Some(behavior) = behavior else {
            self.fail(
                "invalid behavior operand in module flag (unexpected constant)",
                operands.get(0),
            );
            return;
        };
        let id = operands.get(1);
        let (Some(id), Some(name)) = (id, as_string(module, id)) else {
            self.fail(
                "invalid ID operand in module flag (expected metadata string)",
                id,
            );
            return;
        };
        let value = operands.get(2);
        let integer = as_integer(module, value);
        let signed = integer.map(|(bits, value)| sign_extend(bits, value));
        let message = match behavior {
            Behavior::Min if signed.is_none_or(|value| value < 0) => {
                "invalid value for 'min' module flag (expected constant non-negative integer)"
            }
            Behavior::Max if integer.is_none() => {
                "invalid value for 'max' module flag (expected constant integer)"
            }
            Behavior::Append if as_node(module, value).is_none() => {
                "invalid value for 'append'-type module flag (expected a metadata node)"
            }
            _ => "",
        };
        if !message.is_empty() {
            self.fail(message, value);
            return;
        }
        if behavior == Behavior::Require {
            let pair = as_node(module, value)
                .and_then(|pair| NodeOperands::of(module, pair))
                .filter(|pair| pair.len() == 2);
            let Some(pair) = pair else {
                self.fail(
                    "invalid value for 'require' module flag (expected metadata pair)",
                    value,
                );
                return;
            };
            match pair.get(0) {
                Some(name) if as_string(module, Some(name)).is_some() => {
                    self.requirements.push((name, pair.get(1)));
                }
                other => {
                    self.fail(
                        "invalid value for 'require' module flag \
                         (first value operand should be a string)",
                        other,
                    );
                    return;
                }
            }
        } else if let Entry::Vacant(entry) = self.seen.entry(id) {
            entry.insert(flag);
        } else {
            self.fail(
                "module flag identifiers must be unique (or of 'require' type)",
                Some(id),
            );
            return;
        }
        self.visit_value(flag, name, behavior, value);
    }

    /// The values that the flags with a known name may have.
    fn visit_value(
        &mut self,
        flag: MetadataId,
        name: &[u8],
        behavior: Behavior,
        value: Option<MetadataId>,
    ) {
        let module = self.module;
        let integer = as_integer(module, value);
        let named_values: (&str, &[&[u8]]) = match name {
            b"wchar_size" => {
                let signed = integer.map(|(bits, value)| sign_extend(bits, value));
                if signed.is_none_or(|value| value <= 0) {
                    self.fail(
                        "wchar_size metadata requires constant positive integer argument",
                        None,
                    );
                }
                return;
            }
            b"long-double-type" => (
                "long-double-type",
                &[b"float", b"double", b"x86_fp80", b"fp128", b"ppc_fp128"],
            ),
            b"float-abi" => ("float-abi", &[b"soft", b"hard"]),
            b"thread-model" => ("thread-model", &[b"posix", b"single"]),
            b"exception-model" => (
                "exception-model",
                &[
                    b"none",
                    b"dwarf",
                    b"sjlj",
                    b"arm",
                    b"wineh",
                    b"wasm",
                    b"emscripten",
                ],
            ),
            b"target-abi" | b"debugger-tuning" => {
                if as_string(module, value).is_none_or(<[u8]>::is_empty) {
                    let name = String::from_utf8_lossy(name);
                    let message = format!("{name} metadata requires a non-empty string argument");
                    self.fail(message, Some(flag));
                }
                return;
            }
            b"Linker Options" => {
                if !self.has_linker_options {
                    self.fail("'Linker Options' named metadata no longer supported", None);
                }
                return;
            }
            b"SemanticInterposition" => {
                if integer.is_none() {
                    self.fail(
                        "SemanticInterposition metadata requires constant integer argument",
                        None,
                    );
                }
                return;
            }
            b"CG Profile" => {
                // C++ takes the value for a node (divergence D-0058).
                let entries = as_node(module, value).and_then(|id| NodeOperands::of(module, id));
                for entry in entries.iter().flat_map(NodeOperands::iter) {
                    self.visit_cg_profile_entry(entry);
                }
                return;
            }
            _ => {
                self.visit_amdgpu(name, behavior, integer);
                return;
            }
        };
        let (name, allowed) = named_values;
        if behavior != Behavior::Error {
            let message = format!("{name} module flag must use 'error' merge behavior");
            self.fail(message, Some(flag));
            return;
        }
        match as_string(module, value) {
            None => self.fail(format!("{name} metadata requires a string argument"), None),
            Some(value) if !allowed.contains(&value) => {
                self.fail(format!("invalid {name} metadata value"), Some(flag));
            }
            Some(_) => {}
        }
    }

    /// `Verifier::visitModuleFlagCGProfileEntry`.
    fn visit_cg_profile_entry(&mut self, entry: Option<MetadataId>) {
        let module = self.module;
        let operands = as_node(module, entry)
            .and_then(|id| NodeOperands::of(module, id))
            .filter(|operands| operands.len() == 3);
        let Some(operands) = operands else {
            self.fail("expected a MDNode triple", entry);
            return;
        };
        for index in [0, 1] {
            let operand = operands.get(index);
            let is_function = as_constant(module, operand).is_some_and(|(_, value)| {
                let value = OperandKind::Const(value);
                let value = crate::verify_globals::strip_pointer_casts(module, value);
                matches!(value, OperandKind::Function(_))
            });
            if operand.is_some() && !is_function {
                self.fail("expected a Function or null", operand);
            }
        }
        // The type is enough: the count may be `undef`.
        let count = as_constant(module, operands.get(2));
        if !count.is_some_and(|(ty, _)| matches!(module.types.get(ty), Type::Int(_))) {
            self.fail("expected an integer constant", operands.get(2));
        }
    }

    /// `verifyAMDGPUModuleFlag`.
    fn visit_amdgpu(&mut self, name: &[u8], behavior: Behavior, value: Option<(u32, u128)>) {
        let (wanted, merge, limit, allowed) = match name {
            b"amdgpu.buffer.oob.mode" | b"amdgpu.tbuffer.oob.mode" => {
                (Behavior::Max, "max", 2, "0, 1, or 2")
            }
            b"amdgpu.xnack" | b"amdgpu.sramecc" => (Behavior::Error, "error", 1, "0 or 1"),
            _ => return,
        };
        let name = String::from_utf8_lossy(name);
        let message = if behavior != wanted {
            format!("'{name}' module flag must use '{merge}' merge behaviour")
        } else {
            match value {
                None => format!("'{name}' module flag must have a constant integer value"),
                Some((_, value)) if value > limit => {
                    format!("'{name}' module flag must be {allowed}")
                }
                Some(_) => return,
            }
        };
        self.fail(message, None);
    }
}

/// `visitModuleIdents` and `visitModuleCommandLines`, which take a list of
/// nodes of one string each.
fn verify_single_string_entries(module: &Module, named: &str, errors: &mut Vec<VerifyError>) {
    let Some((_, roots)) = named_roots(module, named) else {
        return;
    };
    for &root in roots {
        let Some(operands) = NodeOperands::of(module, root) else {
            continue;
        };
        if operands.len() != 1 {
            let message = format!("incorrect number of operands in {named} metadata");
            fail(errors, message, Some(root));
            return;
        }
        if as_string(module, operands.get(0)).is_none() {
            let message = format!(
                "invalid value for {named} metadata entry operand(the operand should be a string)"
            );
            fail(errors, message, operands.get(0));
            return;
        }
    }
}

/// `Verifier::visitModuleErrnoTBAA`.
fn verify_errno_tbaa(module: &Module, tbaa: &mut TbaaChecks, errors: &mut Vec<VerifyError>) {
    let Some((index, roots)) = named_roots(module, "llvm.errno.tbaa") else {
        return;
    };
    if roots.is_empty() {
        let mut error = Error::verify("llvm.errno.tbaa must have at least one operand");
        push_dumps(&mut error, &[Dump::NamedMetadata(index as u32)]);
        errors.push(error);
    }
    let mut failures = Vec::new();
    for &root in roots {
        tbaa.visit_tag(module, None, root, &mut failures);
    }
    errors.extend(failures.iter().map(|failure| failure.error(None)));
}

/// `Verifier::visitModuleRawSections`. An entry with a wrong value does not
/// end it, but one with an operand of the wrong type does.
fn verify_raw_sections(module: &Module, errors: &mut Vec<VerifyError>) {
    let Some((_, roots)) = named_roots(module, "llvm.raw.sections") else {
        return;
    };
    for &root in roots {
        let Some(operands) = NodeOperands::of(module, root) else {
            continue;
        };
        let (message, goes_on) = if operands.len() != 4 {
            ("llvm.raw.sections entry must have four operands", true)
        } else if as_string(module, operands.get(0)).is_none() {
            (
                "llvm.raw.sections entry operand 0 must be a string (section name)",
                false,
            )
        } else if let Some((_, align)) = as_integer(module, operands.get(1)) {
            if !align.is_power_of_two() {
                (
                    "llvm.raw.sections entry operand 1 must be a power of two (alignment)",
                    true,
                )
            } else {
                match as_integer(module, operands.get(2)) {
                    None => (
                        "llvm.raw.sections entry operand 2 must be an integer (flags)",
                        false,
                    ),
                    Some((_, 0)) if as_string(module, operands.get(3)).is_none() => (
                        "llvm.raw.sections entry operand 3 must be a string (section data)",
                        false,
                    ),
                    Some((_, 0)) => continue,
                    Some(_) => (
                        "llvm.raw.sections entry operand 2 must be zero (flags are reserved for \
                         future use)",
                        true,
                    ),
                }
            }
        } else {
            (
                "llvm.raw.sections entry operand 1 must be an integer (alignment)",
                false,
            )
        };
        fail(errors, message, Some(root));
        if !goes_on {
            return;
        }
    }
}
