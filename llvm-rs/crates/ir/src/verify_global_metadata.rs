//! The checks of `Verifier::visitGlobalValue` for the metadata attached to a
//! function, a global variable or an ifunc: `!associated`,
//! `!absolute_symbol`, `!implicit.ref` and `!elf_section_properties`.

use llvm_rust_support::FastHashMap;

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::function::FuncId;
use crate::inst::{CastOp, MetadataAttachment};
use crate::module::{GlobalId, GlobalKind, MetadataId, Module};
use crate::node_operands::{NodeOperands, as_constant, as_integer};
use crate::ty::Type;
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError};
use crate::verify_metadata_checks::{Failure, RangeChecks, RangeLike, ensure_both, ensure_subject};

/// A global object: what an alias can stand for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlobalObject {
    Function(FuncId),
    /// A variable or an ifunc.
    Global(GlobalId),
}

/// A global object and what its metadata checks look at.
pub(crate) struct ObjectSite<'a> {
    pub object: GlobalObject,
    pub address_space: u32,
    pub is_declaration: bool,
    pub metadata: &'a [MetadataAttachment],
}

/// A value on the way to the global object that a pointer is based on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    Alias(GlobalId),
    Constant(ConstId),
}

/// What the checks of the objects before have found out.
#[derive(Default)]
pub(crate) struct GlobalMetadataChecks {
    ranges: RangeChecks,
    /// The object behind casts and aliases. Many objects can name the end of
    /// one long chain.
    stripped: FastHashMap<Step, Option<GlobalObject>>,
}

impl GlobalMetadataChecks {
    /// Whether `visitGlobalValue` goes on after the metadata. Only a wrong
    /// `!absolute_symbol`, which a function of its own checks, does not end
    /// it.
    pub(crate) fn visit(
        &mut self,
        module: &Module,
        site: &ObjectSite<'_>,
        errors: &mut Vec<VerifyError>,
    ) -> bool {
        if site.metadata.is_empty() {
            return true;
        }
        let mut failures = Vec::new();
        let result = self.check(module, site, &mut failures);
        let goes_on = result.is_ok();
        failures.extend(result.err());
        let subject = Some(match site.object {
            GlobalObject::Function(id) => Dump::Function(id),
            GlobalObject::Global(id) => Dump::Global(id),
        });
        errors.extend(failures.iter().map(|failure| failure.error(subject)));
        goes_on
    }

    fn check(
        &mut self,
        module: &Module,
        site: &ObjectSite<'_>,
        failures: &mut Vec<Failure>,
    ) -> Result<(), Failure> {
        // `getMetadata` returns the last attachment of a kind.
        let last = |kind: &str| {
            let mut attachments = site.metadata.iter().rev();
            let node = attachments.find(|entry| entry.kind == kind)?.node;
            Some((node, NodeOperands::of(module, node)?))
        };
        if let Some((node, operands)) = last("associated") {
            self.associated(module, site, node, &operands)?;
        }
        if let Some((node, _)) = last("absolute_symbol") {
            let bits = module.pointer_bits(site.address_space);
            let kind = RangeLike::AbsoluteSymbol(bits as u32);
            failures.extend(self.ranges.failure(module, node, kind));
        }
        for entry in site.metadata {
            if entry.kind == "implicit.ref" {
                self.implicit_ref(module, site, entry.node)?;
            }
        }
        if let Some((node, operands)) = last("elf_section_properties") {
            elf_section_properties(module, node, &operands)?;
        }
        Ok(())
    }

    fn associated(
        &mut self,
        module: &Module,
        site: &ObjectSite<'_>,
        node: MetadataId,
        operands: &NodeOperands<'_>,
    ) -> Result<(), Failure> {
        ensure_both(
            operands.len() == 1,
            "associated metadata must have one operand",
            node,
        )?;
        ensure_both(
            operands.get(0).is_some(),
            "associated metadata must have a global value",
            node,
        )?;
        let Some((ty, value)) = as_constant(module, operands.get(0)) else {
            let message = "associated metadata must be ValueAsMetadata";
            return Err(Failure::subject_and_node(message, node));
        };
        ensure_both(
            matches!(module.types.get(ty), Type::Pointer(_)),
            "associated value must be pointer typed",
            node,
        )?;
        ensure_both(
            self.stripped(module, value) != Some(site.object),
            "global values should not associate to themselves",
            node,
        )
    }

    fn implicit_ref(
        &mut self,
        module: &Module,
        site: &ObjectSite<'_>,
        node: MetadataId,
    ) -> Result<(), Failure> {
        ensure_subject(
            !site.is_declaration,
            "ref metadata must not be placed on a declaration",
        )?;
        let Some(operands) = NodeOperands::of(module, node) else {
            return Ok(());
        };
        ensure_both(
            operands.len() == 1,
            "ref metadata must have one operand",
            node,
        )?;
        let Some((ty, value)) = as_constant(module, operands.get(0)) else {
            let message = "ref metadata must be ValueAsMetadata";
            return Err(Failure::subject_and_node(message, node));
        };
        ensure_both(
            matches!(module.types.get(ty), Type::Pointer(_)),
            "ref value must be pointer typed",
            node,
        )?;
        ensure_both(
            self.stripped(module, value) != Some(site.object),
            "values should not reference themselves",
            node,
        )
    }

    /// `Value::stripPointerCastsAndAliases`, when it ends at a global object.
    fn stripped(&mut self, module: &Module, value: ConstId) -> Option<GlobalObject> {
        let mut path = Vec::new();
        let mut step = Step::Constant(value);
        let object = loop {
            if let Some(known) = self.stripped.get(&step) {
                break *known;
            }
            // Aliases in a cycle stand for no object.
            self.stripped.insert(step, None);
            path.push(step);
            let next = match step {
                Step::Alias(id) => module.globals[id].init.map(OperandKind::Const),
                Step::Constant(id) => stripped_once(module, id),
            };
            step = match next {
                Some(OperandKind::Const(id)) => Step::Constant(id),
                Some(OperandKind::Function(id)) => break Some(GlobalObject::Function(id)),
                Some(OperandKind::Global(id)) if module.globals[id].kind == GlobalKind::Alias => {
                    Step::Alias(id)
                }
                Some(OperandKind::Global(id)) => break Some(GlobalObject::Global(id)),
                _ => break None,
            };
        };
        if object.is_some() {
            for step in path {
                self.stripped.insert(step, object);
            }
        }
        object
    }
}

/// The value under a cast or a `getelementptr` with only zero indices, or
/// the global value that a constant is.
pub(crate) fn stripped_once(module: &Module, id: ConstId) -> Option<OperandKind> {
    let is_zero = |operand: OperandKind| {
        matches!(operand, OperandKind::Const(id)
            if matches!(module.constant(id).kind, ConstKind::Int(0) | ConstKind::ZeroInitializer))
    };
    Some(match &module.constant(id).kind {
        ConstKind::Global(global) => OperandKind::Global(*global),
        ConstKind::Function(function) => OperandKind::Function(*function),
        ConstKind::Expr(ConstExpr::Cast {
            op: CastOp::BitCast | CastOp::AddrSpaceCast,
            value,
        }) => value.kind(),
        ConstKind::Expr(ConstExpr::Gep(gep))
            if gep.indices.iter().all(|index| is_zero(index.value.kind())) =>
        {
            gep.ptr.kind()
        }
        _ => return None,
    })
}

fn elf_section_properties(
    module: &Module,
    node: MetadataId,
    operands: &NodeOperands<'_>,
) -> Result<(), Failure> {
    ensure_both(
        operands.len() == 2,
        "elf_section_properties metadata must have two operands",
        node,
    )?;
    let messages = [
        [
            "type field must be ConstantAsMetadata",
            "type field must be ConstantInt",
        ],
        [
            "entsize field must be ConstantAsMetadata",
            "entsize field must be ConstantInt",
        ],
    ];
    for (operand, [constant, integer]) in operands.iter().zip(messages) {
        ensure_both(as_constant(module, operand).is_some(), constant, node)?;
        ensure_both(as_integer(module, operand).is_some(), integer, node)?;
    }
    Ok(())
}
