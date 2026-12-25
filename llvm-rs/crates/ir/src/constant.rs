//! Constants and the module-level constant pool.

use llvm_rust_support::{Arena, Idx};

use crate::function::{BlockId, FuncId};
use crate::inst::{BinOp, CastOp, GepIndex};
use crate::module::GlobalId;
use crate::ty::TypeId;
use crate::value::Operand;

/// Handle to a constant.
pub type ConstId = Idx<Constant>;

/// A constant value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constant {
    pub ty: TypeId,
    pub kind: ConstKind,
}

/// The payload of a [`Constant`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstKind {
    /// Integer value, stored zero-extended in a `u128`.
    Int(u128),
    /// Floating-point bit pattern. `f32` uses the low 32 bits.
    Float(u64),
    Float128(u128),
    Null,
    Undef,
    Poison,
    ZeroInitializer,
    /// Array, vector, or struct aggregate.
    Aggregate(Vec<ConstId>),
    /// `c"..."` byte string.
    String(Vec<u8>),
    /// Metadata string, spelled `!"..."`.
    MetadataString(Vec<u8>),
    /// Constant expression such as a GEP or a pointer cast.
    Expr(ConstExpr),
    Global(GlobalId),
    Function(FuncId),
    /// `blockaddress(@function, %block)`.
    BlockAddress {
        function: FuncId,
        block: BlockId,
    },
    /// `asm [sideeffect] [alignstack] [inteldialect] [unwind] "...", "..."`.
    InlineAsm(Box<InlineAsmData>),
}

/// Boxed payload for a constant `getelementptr` expression.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GepExpr {
    pub flags: u32,
    pub inrange: Option<(i128, i128)>,
    pub source_ty: TypeId,
    pub ptr: Operand,
    pub indices: Vec<GepIndex>,
}

/// Boxed payload for an inline assembly constant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineAsmData {
    pub fn_ty: TypeId,
    pub asm: Vec<u8>,
    pub constraints: Vec<u8>,
    pub sideeffect: bool,
    pub alignstack: bool,
    pub inteldialect: bool,
    pub unwind: bool,
}

/// A constant expression.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ConstExpr {
    /// `getelementptr` over constant operands.
    Gep(Box<GepExpr>),
    /// A cast between constant operands.
    Cast {
        op: CastOp,
        value: Operand,
    },
    /// `dso_local_equivalent` over a global function value.
    DsoLocalEquivalent {
        value: Operand,
    },
    /// `no_cfi` over a global function value.
    NoCfi {
        value: Operand,
    },
    /// A unary operation over a constant operand.
    Unary {
        op: u32,
        value: Operand,
    },
    /// A `select` over constant operands.
    Select {
        cond: Operand,
        true_value: Operand,
        false_value: Operand,
    },
    /// A comparison over constant operands.
    Cmp {
        pred: u32,
        is_float: bool,
        lhs: Operand,
        rhs: Operand,
    },
    /// A binary operation over constant operands.
    Binary {
        op: BinOp,
        lhs: Operand,
        rhs: Operand,
        flags: u32,
    },
    InsertElement {
        vector: Operand,
        value: Operand,
        index: Operand,
    },
    ExtractElement {
        vector: Operand,
        index: Operand,
    },
    ShuffleVector {
        lhs: Operand,
        rhs: Operand,
        mask: Operand,
    },
    Ptrauth {
        operands: Vec<Operand>,
    },
}

impl Constant {
    /// Creates a constant.
    pub const fn new(ty: TypeId, kind: ConstKind) -> Self {
        Self { ty, kind }
    }

    /// Returns true when the constant is an integer.
    pub const fn is_int(&self) -> bool {
        matches!(self.kind, ConstKind::Int(_))
    }
}

/// Constant pool used by one module.
pub type ConstantPool = Arena<Constant>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_kind_and_type() {
        let constant = Constant::new(3, ConstKind::Int(7));
        assert_eq!(constant.ty, 3);
        assert!(constant.is_int());
    }
}
