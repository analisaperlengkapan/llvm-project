//! The operands of a metadata node as C++ LLVM lists them.
//!
//! A check that C++ writes with `MDNode::getNumOperands` and `getOperand`
//! works on any node, so `!DIExpression()` is an empty node and a `!DIFile`
//! one with four operands. The specialized nodes keep their operands in named
//! fields; this view puts them in the order of their `getImpl`
//! (`llvm/lib/IR/DebugInfoMetadata.cpp`).

use crate::constant::{ConstId, ConstKind};
use crate::debug::DebugKind;
use crate::module::{Metadata, MetadataId, MetadataOperand, Module};
use crate::ty::{Type, TypeId};

/// The most operands a specialized node has: a `DICompositeType`'s.
const MAX_FIXED: usize = 18;

/// The operands of one node. Making it copies no operand list, so a check
/// that reads only the first operands of a wide node stays cheap.
pub(crate) enum NodeOperands<'a> {
    Tuple(&'a [MetadataOperand]),
    Generic {
        header: Option<MetadataId>,
        operands: &'a [Option<MetadataId>],
    },
    Fixed {
        operands: [Option<MetadataId>; MAX_FIXED],
        len: usize,
    },
}

impl<'a> NodeOperands<'a> {
    /// The operands of `id`, or `None` when it is no `MDNode`.
    pub(crate) fn of(module: &'a Module, id: MetadataId) -> Option<Self> {
        Some(match module.metadata(id) {
            Metadata::Node { operands, .. } => Self::Tuple(operands),
            Metadata::Debug(node) => match &node.kind {
                DebugKind::Generic {
                    header, operands, ..
                } => Self::Generic {
                    header: *header,
                    operands,
                },
                kind => Self::specialized(kind),
            },
            Metadata::Location { location, .. } => match location.inlined_at {
                Some(inlined_at) => Self::fixed([location.scope, Some(inlined_at)]),
                None => Self::fixed([location.scope]),
            },
            _ => return None,
        })
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Tuple(operands) => operands.len(),
            Self::Generic { operands, .. } => 1 + operands.len(),
            Self::Fixed { len, .. } => *len,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The operand at `index`: `None` when it is null, and past the end.
    pub(crate) fn get(&self, index: usize) -> Option<MetadataId> {
        match self {
            Self::Tuple(operands) => operands.get(index)?.child(),
            Self::Generic { header, operands } => match index.checked_sub(1) {
                None => *header,
                Some(index) => operands.get(index).copied().flatten(),
            },
            Self::Fixed { operands, .. } => operands.get(index).copied().flatten(),
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Option<MetadataId>> + '_ {
        (0..self.len()).map(|index| self.get(index))
    }

    fn fixed<const N: usize>(list: [Option<MetadataId>; N]) -> Self {
        let mut operands = [None; MAX_FIXED];
        operands[..N].copy_from_slice(&list);
        Self::Fixed { operands, len: N }
    }

    fn specialized(kind: &DebugKind) -> Self {
        match *kind {
            // A DIArgList is no MDNode, and no node refers to one.
            DebugKind::AssignId
            | DebugKind::Expression { .. }
            | DebugKind::ArgList { .. }
            | DebugKind::Generic { .. } => Self::fixed([]),
            DebugKind::File {
                filename,
                directory,
                checksum,
                source,
                ..
            } => Self::fixed([filename, directory, checksum, source]),
            DebugKind::BasicType {
                name,
                scope,
                file,
                size,
                ..
            }
            | DebugKind::FixedPointType {
                name,
                scope,
                file,
                size,
                ..
            } => Self::fixed([file, scope, name, size, None]),
            DebugKind::StringType {
                name,
                string_length,
                string_length_exp,
                string_location_exp,
                size,
                char_type,
                ..
            } => Self::fixed([
                None,
                None,
                name,
                size,
                None,
                string_length,
                string_length_exp,
                string_location_exp,
                char_type,
            ]),
            DebugKind::SubroutineType { types, .. } => {
                Self::fixed([None, None, None, None, None, types])
            }
            DebugKind::CompileUnit {
                file,
                producer,
                flags,
                split_debug_filename,
                enums,
                retained_types,
                globals,
                imports,
                macros,
                sysroot,
                sdk,
                ..
            } => Self::fixed([
                file,
                producer,
                flags,
                split_debug_filename,
                enums,
                retained_types,
                globals,
                imports,
                macros,
                sysroot,
                sdk,
            ]),
            DebugKind::Subprogram {
                scope,
                name,
                linkage_name,
                file,
                ty,
                containing_type,
                unit,
                template_params,
                declaration,
                retained_nodes,
                thrown_types,
                annotations,
                target_func_name,
                ..
            } => {
                let list = [
                    file,
                    scope,
                    name,
                    linkage_name,
                    ty,
                    unit,
                    declaration,
                    retained_nodes,
                    containing_type,
                    template_params,
                    thrown_types,
                    annotations,
                    target_func_name,
                ];
                // The last five are left out from the end while they are null.
                let given = list.iter().rposition(Option::is_some);
                let mut view = Self::fixed(list);
                if let Self::Fixed { len, .. } = &mut view {
                    *len = given.map_or(0, |last| last + 1).max(8);
                }
                view
            }
            DebugKind::LocalVariable {
                scope,
                name,
                file,
                ty,
                annotations,
                ..
            } => Self::fixed([scope, name, file, ty, annotations]),
            DebugKind::LexicalBlock { scope, file, .. }
            | DebugKind::LexicalBlockFile { scope, file, .. } => Self::fixed([file, scope]),
            DebugKind::Label {
                scope, name, file, ..
            } => Self::fixed([scope, name, file]),
            DebugKind::Macro { name, value, .. } => Self::fixed([name, value]),
            DebugKind::MacroFile { file, nodes, .. } => Self::fixed([file, nodes]),
            DebugKind::TemplateTypeParameter { name, ty, .. } => Self::fixed([name, ty]),
            DebugKind::TemplateValueParameter {
                name, ty, value, ..
            } => Self::fixed([name, ty, value]),
            DebugKind::Namespace { scope, name, .. } => Self::fixed([None, scope, name]),
            DebugKind::ImportedEntity {
                name,
                scope,
                entity,
                file,
                elements,
                ..
            } => Self::fixed([scope, entity, name, file, elements]),
            DebugKind::GlobalVariable {
                name,
                linkage_name,
                scope,
                file,
                ty,
                declaration,
                template_params,
                annotations,
                ..
            } => Self::fixed([
                scope,
                name,
                file,
                ty,
                name,
                linkage_name,
                declaration,
                template_params,
                annotations,
            ]),
            DebugKind::GlobalVariableExpression {
                variable,
                expression,
            } => Self::fixed([variable, expression]),
            DebugKind::DerivedType {
                name,
                scope,
                file,
                base_type,
                size,
                offset,
                extra_data,
                annotations,
                ..
            } => Self::fixed([
                file,
                scope,
                name,
                size,
                offset,
                base_type,
                extra_data,
                annotations,
            ]),
            DebugKind::Enumerator { name, .. } => Self::fixed([name]),
            DebugKind::Subrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            }
            | DebugKind::GenericSubrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            } => Self::fixed([count, lower_bound, upper_bound, stride]),
            DebugKind::SubrangeType {
                name,
                scope,
                file,
                size,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias,
                ..
            } => Self::fixed([
                file,
                scope,
                name,
                size,
                None,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias,
            ]),
            DebugKind::CompositeType {
                name,
                scope,
                file,
                base_type,
                size,
                offset,
                elements,
                vtable_holder,
                template_params,
                identifier,
                discriminator,
                data_location,
                associated,
                allocated,
                rank,
                annotations,
                specification,
                bit_stride,
                ..
            } => Self::fixed([
                file,
                scope,
                name,
                size,
                offset,
                base_type,
                elements,
                vtable_holder,
                template_params,
                identifier,
                discriminator,
                data_location,
                associated,
                allocated,
                rank,
                annotations,
                specification,
                bit_stride,
            ]),
            DebugKind::CommonBlock {
                scope,
                declaration,
                name,
                file,
                ..
            } => Self::fixed([scope, declaration, name, file]),
            DebugKind::Module {
                file,
                scope,
                name,
                config_macros,
                include_path,
                apinotes,
                ..
            } => Self::fixed([file, scope, name, config_macros, include_path, apinotes]),
            DebugKind::ObjCProperty {
                name,
                file,
                setter,
                getter,
                ty,
                ..
            } => Self::fixed([name, file, getter, setter, ty]),
        }
    }
}

/// `dyn_cast_or_null<MDNode>`.
pub(crate) fn as_node(module: &Module, operand: Option<MetadataId>) -> Option<MetadataId> {
    operand.filter(|&id| module.metadata(id).is_node())
}

/// The bytes of an operand that is an `MDString`.
pub(crate) fn as_string(module: &Module, operand: Option<MetadataId>) -> Option<&[u8]> {
    match module.metadata(operand?) {
        Metadata::String(text) => Some(text.as_ref()),
        _ => None,
    }
}

/// The type and the value of an operand that is a `ConstantAsMetadata`.
pub(crate) fn as_constant(
    module: &Module,
    operand: Option<MetadataId>,
) -> Option<(TypeId, ConstId)> {
    match *module.metadata(operand?) {
        Metadata::Value { ty, value } => Some((ty, value)),
        _ => None,
    }
}

/// `mdconst::dyn_extract_or_null<ConstantInt>`: the width and the value. A
/// constant of a byte type (`b8 1`) is no `ConstantInt`.
pub(crate) fn as_integer(module: &Module, operand: Option<MetadataId>) -> Option<(u32, u128)> {
    let (ty, value) = as_constant(module, operand)?;
    let Type::Int(bits) = *module.types.get(ty) else {
        return None;
    };
    match module.constant(value).kind {
        ConstKind::Int(value) => Some((bits, value)),
        ConstKind::ZeroInitializer => Some((bits, 0)),
        _ => None,
    }
}

/// An integer of `bits` bits in two's complement, as a signed `APInt` reads
/// it.
pub(crate) fn sign_extend(bits: u32, value: u128) -> i128 {
    if bits == 0 || bits >= 128 {
        return value as i128;
    }
    let shift = 128 - bits;
    ((value << shift) as i128) >> shift
}
