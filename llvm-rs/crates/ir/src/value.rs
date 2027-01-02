//! Instruction operands.

use core::fmt;
use core::num::NonZeroU32;

use crate::constant::ConstId;
use crate::function::{FuncId, LocalId};
use crate::module::{GlobalId, MetadataId};
use crate::ty::TypeId;

const TAG_MASK: u32 = 0b111;
const MAX_ID: u32 = 1 << 29;
const TAG_LOCAL: u32 = 1;
const TAG_CONST: u32 = 2;
const TAG_GLOBAL: u32 = 3;
const TAG_FUNCTION: u32 = 4;
const TAG_METADATA: u32 = 5;

/// What an operand refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OperandKind {
    Local(LocalId),
    Const(ConstId),
    Global(GlobalId),
    Function(FuncId),
    Metadata(MetadataId),
}

/// A typed operand. The type is kept next to the handle so the printer and
/// verifier do not need to chase every reference.
///
/// Handles pack a three-bit tag with the ID, so constructors and
/// [`Operand::set_kind`] panic for IDs at or above `2^29`.
///
/// invariant: 1 <= self.packed.get() % 8 && self.packed.get() % 8 <= 5
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Operand {
    pub ty: TypeId,
    packed: NonZeroU32,
}

impl Operand {
    const fn pack(tag: u32, id: u32) -> NonZeroU32 {
        assert!(id < MAX_ID, "operand index is too large");
        match NonZeroU32::new((id << 3) | tag) {
            Some(packed) => packed,
            None => panic!("operand tag must be non-zero"),
        }
    }

    /// Creates a local operand.
    pub const fn local(ty: TypeId, id: LocalId) -> Self {
        Self {
            ty,
            packed: Self::pack(TAG_LOCAL, id),
        }
    }

    /// Creates a constant operand.
    pub const fn constant(ty: TypeId, id: ConstId) -> Self {
        Self {
            ty,
            packed: Self::pack(TAG_CONST, id.raw()),
        }
    }

    /// Creates a global-variable operand.
    pub const fn global(ty: TypeId, id: GlobalId) -> Self {
        Self {
            ty,
            packed: Self::pack(TAG_GLOBAL, id.raw()),
        }
    }

    /// Creates a function operand.
    pub const fn function(ty: TypeId, id: FuncId) -> Self {
        Self {
            ty,
            packed: Self::pack(TAG_FUNCTION, id.raw()),
        }
    }

    /// Creates a metadata operand.
    pub const fn metadata(ty: TypeId, id: MetadataId) -> Self {
        Self {
            ty,
            packed: Self::pack(TAG_METADATA, id.raw()),
        }
    }

    /// Replaces what the operand refers to.
    pub fn set_kind(&mut self, kind: OperandKind) {
        self.packed = match kind {
            OperandKind::Local(id) => Self::pack(TAG_LOCAL, id),
            OperandKind::Const(id) => Self::pack(TAG_CONST, id.raw()),
            OperandKind::Global(id) => Self::pack(TAG_GLOBAL, id.raw()),
            OperandKind::Function(id) => Self::pack(TAG_FUNCTION, id.raw()),
            OperandKind::Metadata(id) => Self::pack(TAG_METADATA, id.raw()),
        };
    }

    /// Returns what the operand refers to.
    #[inline]
    pub const fn kind(self) -> OperandKind {
        let packed = self.packed.get();
        let id = packed >> 3;
        match packed & TAG_MASK {
            TAG_LOCAL => OperandKind::Local(id),
            TAG_CONST => OperandKind::Const(ConstId::from_raw(id)),
            TAG_GLOBAL => OperandKind::Global(GlobalId::from_raw(id)),
            TAG_FUNCTION => OperandKind::Function(FuncId::from_raw(id)),
            TAG_METADATA => OperandKind::Metadata(MetadataId::from_raw(id)),
            _ => panic!("invalid operand tag"),
        }
    }
}

impl fmt::Debug for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Operand")
            .field("ty", &self.ty)
            .field("kind", &self.kind())
            .finish()
    }
}
