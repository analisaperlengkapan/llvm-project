//! Instructions and their operand shapes.

use core::fmt;
use core::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;

use llvm_rust_support::FastHashMap;

use crate::constant::ConstId;
use crate::debug::DebugRecord;
use crate::function::BlockId;
use crate::module::MetadataId;
use crate::ty::TypeId;
use crate::value::Operand;

/// Handle to an instruction inside a function.
pub type InstId = llvm_rust_support::Idx<Instruction>;

/// Indices of an `extractvalue` or `insertvalue`.
///
/// Shared, because expansion creates millions of one-index lists that are
/// all either `[0]` or `[1]`.
pub type AggregateIndices = Arc<[u32]>;

/// Integer binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    UDiv,
    SDiv,
    URem,
    SRem,
    Shl,
    LShr,
    AShr,
    And,
    Or,
    Xor,
    FAdd,
    FSub,
    FMul,
    FDiv,
    FRem,
}

impl BinOp {
    /// Returns the textual mnemonic.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::UDiv => "udiv",
            Self::SDiv => "sdiv",
            Self::URem => "urem",
            Self::SRem => "srem",
            Self::Shl => "shl",
            Self::LShr => "lshr",
            Self::AShr => "ashr",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::FAdd => "fadd",
            Self::FSub => "fsub",
            Self::FMul => "fmul",
            Self::FDiv => "fdiv",
            Self::FRem => "frem",
        }
    }

    /// Returns true for the floating-point operators.
    pub const fn is_float(self) -> bool {
        matches!(
            self,
            Self::FAdd | Self::FSub | Self::FMul | Self::FDiv | Self::FRem
        )
    }

    /// Parses a mnemonic.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "add" => Self::Add,
            "sub" => Self::Sub,
            "mul" => Self::Mul,
            "udiv" => Self::UDiv,
            "sdiv" => Self::SDiv,
            "urem" => Self::URem,
            "srem" => Self::SRem,
            "shl" => Self::Shl,
            "lshr" => Self::LShr,
            "ashr" => Self::AShr,
            "and" => Self::And,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "fadd" => Self::FAdd,
            "fsub" => Self::FSub,
            "fmul" => Self::FMul,
            "fdiv" => Self::FDiv,
            "frem" => Self::FRem,
            _ => return None,
        })
    }
}

/// Unary floating-point operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    FNeg,
}

impl UnOp {
    /// Returns the textual mnemonic.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FNeg => "fneg",
        }
    }
}

/// Cast operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CastOp {
    Trunc,
    ZExt,
    SExt,
    FPToUI,
    FPToSI,
    UIToFP,
    SIToFP,
    FPTrunc,
    FPExt,
    PtrToInt,
    PtrToAddr,
    IntToPtr,
    BitCast,
    AddrSpaceCast,
}

impl CastOp {
    /// Returns the textual mnemonic.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trunc => "trunc",
            Self::ZExt => "zext",
            Self::SExt => "sext",
            Self::FPToUI => "fptoui",
            Self::FPToSI => "fptosi",
            Self::UIToFP => "uitofp",
            Self::SIToFP => "sitofp",
            Self::FPTrunc => "fptrunc",
            Self::FPExt => "fpext",
            Self::PtrToInt => "ptrtoint",
            Self::PtrToAddr => "ptrtoaddr",
            Self::IntToPtr => "inttoptr",
            Self::BitCast => "bitcast",
            Self::AddrSpaceCast => "addrspacecast",
        }
    }

    /// Returns true for casts that carry fast-math flags.
    pub const fn is_fp_cast(self) -> bool {
        matches!(
            self,
            Self::FPToUI | Self::FPToSI | Self::UIToFP | Self::SIToFP | Self::FPTrunc | Self::FPExt
        )
    }

    /// Parses a mnemonic.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "trunc" => Self::Trunc,
            "zext" => Self::ZExt,
            "sext" => Self::SExt,
            "fptoui" => Self::FPToUI,
            "fptosi" => Self::FPToSI,
            "uitofp" => Self::UIToFP,
            "sitofp" => Self::SIToFP,
            "fptrunc" => Self::FPTrunc,
            "fpext" => Self::FPExt,
            "ptrtoint" => Self::PtrToInt,
            "ptrtoaddr" => Self::PtrToAddr,
            "inttoptr" => Self::IntToPtr,
            "bitcast" => Self::BitCast,
            "addrspacecast" => Self::AddrSpaceCast,
            _ => return None,
        })
    }
}

/// Integer comparison predicates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IcmpPred {
    Eq,
    Ne,
    Ugt,
    Uge,
    Ult,
    Ule,
    Sgt,
    Sge,
    Slt,
    Sle,
}

impl IcmpPred {
    /// Returns the textual predicate.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Ugt => "ugt",
            Self::Uge => "uge",
            Self::Ult => "ult",
            Self::Ule => "ule",
            Self::Sgt => "sgt",
            Self::Sge => "sge",
            Self::Slt => "slt",
            Self::Sle => "sle",
        }
    }

    /// Decodes a bitcode predicate.
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::Eq,
            1 => Self::Ne,
            2 => Self::Ugt,
            3 => Self::Uge,
            4 => Self::Ult,
            5 => Self::Ule,
            6 => Self::Sgt,
            7 => Self::Sge,
            8 => Self::Slt,
            9 => Self::Sle,
            _ => return None,
        })
    }

    /// Parses a predicate.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "eq" => Self::Eq,
            "ne" => Self::Ne,
            "ugt" => Self::Ugt,
            "uge" => Self::Uge,
            "ult" => Self::Ult,
            "ule" => Self::Ule,
            "sgt" => Self::Sgt,
            "sge" => Self::Sge,
            "slt" => Self::Slt,
            "sle" => Self::Sle,
            _ => return None,
        })
    }
}

/// Floating-point comparison predicates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FcmpPred {
    False,
    Oeq,
    Ogt,
    Oge,
    Olt,
    Ole,
    One,
    Ord,
    Ueq,
    Ugt,
    Uge,
    Ult,
    Ule,
    Une,
    Uno,
    True,
}

impl FcmpPred {
    /// Returns the textual predicate.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::False => "false",
            Self::Oeq => "oeq",
            Self::Ogt => "ogt",
            Self::Oge => "oge",
            Self::Olt => "olt",
            Self::Ole => "ole",
            Self::One => "one",
            Self::Ord => "ord",
            Self::Ueq => "ueq",
            Self::Ugt => "ugt",
            Self::Uge => "uge",
            Self::Ult => "ult",
            Self::Ule => "ule",
            Self::Une => "une",
            Self::Uno => "uno",
            Self::True => "true",
        }
    }

    /// Decodes a bitcode predicate.
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::False,
            1 => Self::Oeq,
            2 => Self::Ogt,
            3 => Self::Oge,
            4 => Self::Olt,
            5 => Self::Ole,
            6 => Self::One,
            7 => Self::Ord,
            8 => Self::Ueq,
            9 => Self::Ugt,
            10 => Self::Uge,
            11 => Self::Ult,
            12 => Self::Ule,
            13 => Self::Une,
            14 => Self::Uno,
            15 => Self::True,
            _ => return None,
        })
    }

    /// Parses a predicate.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "false" => Self::False,
            "oeq" => Self::Oeq,
            "ogt" => Self::Ogt,
            "oge" => Self::Oge,
            "olt" => Self::Olt,
            "ole" => Self::Ole,
            "one" => Self::One,
            "ord" => Self::Ord,
            "ueq" => Self::Ueq,
            "ugt" => Self::Ugt,
            "uge" => Self::Uge,
            "ult" => Self::Ult,
            "ule" => Self::Ule,
            "une" => Self::Une,
            "uno" => Self::Uno,
            "true" => Self::True,
            _ => return None,
        })
    }
}

/// Integer overflow and exactness flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntFlags {
    pub nsw: bool,
    pub nuw: bool,
    pub exact: bool,
    pub disjoint: bool,
}

impl IntFlags {
    /// Returns true when no flag is set.
    pub const fn is_empty(self) -> bool {
        !self.nsw && !self.nuw && !self.exact && !self.disjoint
    }
}

/// Fast-math flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FastMath(u8);

impl FastMath {
    const FAST: u8 = 1 << 0;
    const NNAN: u8 = 1 << 1;
    const NINF: u8 = 1 << 2;
    const NSZ: u8 = 1 << 3;
    const ARCP: u8 = 1 << 4;
    const CONTRACT: u8 = 1 << 5;
    const AFN: u8 = 1 << 6;
    const REASSOC: u8 = 1 << 7;

    /// Returns true for `fast`.
    #[inline]
    pub const fn fast(self) -> bool {
        self.0 & Self::FAST != 0
    }

    /// Returns true for `nnan`.
    #[inline]
    pub const fn nnan(self) -> bool {
        self.0 & Self::NNAN != 0
    }

    /// Returns true for `ninf`.
    #[inline]
    pub const fn ninf(self) -> bool {
        self.0 & Self::NINF != 0
    }

    /// Returns true for `nsz`.
    #[inline]
    pub const fn nsz(self) -> bool {
        self.0 & Self::NSZ != 0
    }

    /// Returns true for `arcp`.
    #[inline]
    pub const fn arcp(self) -> bool {
        self.0 & Self::ARCP != 0
    }

    /// Returns true for `contract`.
    #[inline]
    pub const fn contract(self) -> bool {
        self.0 & Self::CONTRACT != 0
    }

    /// Returns true for `afn`.
    #[inline]
    pub const fn afn(self) -> bool {
        self.0 & Self::AFN != 0
    }

    /// Returns true for `reassoc`.
    #[inline]
    pub const fn reassoc(self) -> bool {
        self.0 & Self::REASSOC != 0
    }

    /// Returns true when no flag is set.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the LLVM bitcode encoding of these flags.
    pub const fn to_bits(self) -> u64 {
        if self.fast() {
            return 0xfe;
        }
        ((self.0 & Self::NNAN != 0) as u64) << 1
            | ((self.0 & Self::NINF != 0) as u64) << 2
            | ((self.0 & Self::NSZ != 0) as u64) << 3
            | ((self.0 & Self::ARCP != 0) as u64) << 4
            | ((self.0 & Self::CONTRACT != 0) as u64) << 5
            | ((self.0 & Self::AFN != 0) as u64) << 6
            | ((self.0 & Self::REASSOC != 0) as u64) << 7
    }

    /// Decodes an LLVM bitcode flag word.
    pub fn from_bits(bits: u64) -> Self {
        let mut flags = Self::default();
        if bits & 1 != 0 || bits & 0xfe == 0xfe {
            flags.set("fast");
            return flags;
        }
        for (bit, name) in [
            (1, "nnan"),
            (2, "ninf"),
            (3, "nsz"),
            (4, "arcp"),
            (5, "contract"),
            (6, "afn"),
            (7, "reassoc"),
        ] {
            if bits & (1 << bit) != 0 {
                flags.set(name);
            }
        }
        flags
    }

    /// Adds one flag by name. Returns false for an unknown name.
    pub fn set(&mut self, name: &str) -> bool {
        let flag = match name {
            "fast" => Self::FAST,
            "nnan" => Self::NNAN,
            "ninf" => Self::NINF,
            "nsz" => Self::NSZ,
            "arcp" => Self::ARCP,
            "contract" => Self::CONTRACT,
            "afn" => Self::AFN,
            "reassoc" => Self::REASSOC,
            _ => return false,
        };
        self.0 |= flag;
        true
    }
}

/// Instruction alignment; zero is not a valid alignment.
pub type Alignment = Option<NonZeroU64>;

/// Encodes an optional alignment.
#[inline]
pub fn alignment(value: Option<u64>) -> Alignment {
    value.map(|value| NonZeroU64::new(value).expect("alignment must be non-zero"))
}

/// Decodes an optional alignment.
#[inline]
pub fn alignment_value(align: Alignment) -> Option<u64> {
    align.map(NonZeroU64::get)
}

/// One `getelementptr` index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GepIndex {
    pub ty: TypeId,
    pub value: Operand,
}

/// Call tail marker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TailKind {
    #[default]
    None,
    Tail,
    MustTail,
    NoTail,
}

impl TailKind {
    /// Returns the textual prefix, including a trailing space.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Tail => "tail ",
            Self::MustTail => "musttail ",
            Self::NoTail => "notail ",
        }
    }
}

/// Atomic ordering used by fences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicOrdering {
    NotAtomic,
    Unordered,
    Monotonic,
    Acquire,
    Release,
    AcquireRelease,
    SequentiallyConsistent,
}

impl AtomicOrdering {
    /// Returns the textual spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotAtomic => "not_atomic",
            Self::Unordered => "unordered",
            Self::Monotonic => "monotonic",
            Self::Acquire => "acquire",
            Self::Release => "release",
            Self::AcquireRelease => "acq_rel",
            Self::SequentiallyConsistent => "seq_cst",
        }
    }

    /// Parses an atomic ordering.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "not_atomic" => Self::NotAtomic,
            "unordered" => Self::Unordered,
            "monotonic" => Self::Monotonic,
            "acquire" => Self::Acquire,
            "release" => Self::Release,
            "acq_rel" => Self::AcquireRelease,
            "seq_cst" => Self::SequentiallyConsistent,
            _ => return None,
        })
    }

    /// Returns the bitcode encoding.
    pub const fn code(self) -> u64 {
        match self {
            Self::NotAtomic => 0,
            Self::Unordered => 1,
            Self::Monotonic => 2,
            Self::Acquire => 3,
            Self::Release => 4,
            Self::AcquireRelease => 5,
            Self::SequentiallyConsistent => 6,
        }
    }

    /// Decodes a bitcode ordering.
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::NotAtomic,
            1 => Self::Unordered,
            2 => Self::Monotonic,
            3 => Self::Acquire,
            4 => Self::Release,
            5 => Self::AcquireRelease,
            6 => Self::SequentiallyConsistent,
            _ => return None,
        })
    }

    /// Returns true when the ordering is valid on a fence.
    pub const fn is_fence_valid(self) -> bool {
        matches!(
            self,
            Self::Acquire | Self::Release | Self::AcquireRelease | Self::SequentiallyConsistent
        )
    }

    /// Returns true when the ordering is valid on an atomic load.
    pub const fn is_load_valid(self) -> bool {
        matches!(
            self,
            Self::Unordered | Self::Monotonic | Self::Acquire | Self::SequentiallyConsistent
        )
    }

    /// Returns true when the ordering is valid on an atomic store.
    pub const fn is_store_valid(self) -> bool {
        matches!(
            self,
            Self::Unordered | Self::Monotonic | Self::Release | Self::SequentiallyConsistent
        )
    }

    /// Returns true when the ordering is valid on an atomicrmw.
    pub const fn is_rmw_valid(self) -> bool {
        matches!(
            self,
            Self::Monotonic
                | Self::Acquire
                | Self::Release
                | Self::AcquireRelease
                | Self::SequentiallyConsistent
        )
    }

    /// Returns true when the ordering is valid as a cmpxchg success ordering.
    pub const fn is_cmpxchg_success_valid(self) -> bool {
        self.is_rmw_valid()
    }

    /// Returns true when the ordering is valid as a cmpxchg failure ordering.
    pub const fn is_cmpxchg_failure_valid(self) -> bool {
        matches!(
            self,
            Self::Monotonic | Self::Acquire | Self::SequentiallyConsistent
        )
    }

    /// Returns true when the operation is atomic.
    pub const fn is_atomic(self) -> bool {
        !matches!(self, Self::NotAtomic)
    }
}

/// Synchronization scope used by fences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncScope {
    #[default]
    System,
    SingleThread,
    Custom(u8),
}

impl SyncScope {
    /// Returns the built-in bitcode encoding.
    pub const fn builtin_code(&self) -> Option<u64> {
        match self {
            Self::SingleThread => Some(0),
            Self::System => Some(1),
            Self::Custom(_) => None,
        }
    }
}

/// Operations supported by `atomicrmw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicRmwOp {
    Xchg,
    Add,
    Sub,
    And,
    Nand,
    Or,
    Xor,
    Max,
    Min,
    UMax,
    UMin,
    FAdd,
    FSub,
    FMax,
    FMin,
    UIncWrap,
    UDecWrap,
    USubCond,
    USubSat,
    FMaximum,
    FMinimum,
    FMaximumNum,
    FMinimumNum,
}

impl AtomicRmwOp {
    /// Returns the textual spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xchg => "xchg",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::And => "and",
            Self::Nand => "nand",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Max => "max",
            Self::Min => "min",
            Self::UMax => "umax",
            Self::UMin => "umin",
            Self::FAdd => "fadd",
            Self::FSub => "fsub",
            Self::FMax => "fmax",
            Self::FMin => "fmin",
            Self::UIncWrap => "uinc_wrap",
            Self::UDecWrap => "udec_wrap",
            Self::USubCond => "usub_cond",
            Self::USubSat => "usub_sat",
            Self::FMaximum => "fmaximum",
            Self::FMinimum => "fminimum",
            Self::FMaximumNum => "fmaximumnum",
            Self::FMinimumNum => "fminimumnum",
        }
    }

    /// Returns true when the operation works on floating-point values.
    pub const fn is_float(self) -> bool {
        matches!(
            self,
            Self::FAdd
                | Self::FSub
                | Self::FMax
                | Self::FMin
                | Self::FMaximum
                | Self::FMinimum
                | Self::FMaximumNum
                | Self::FMinimumNum
        )
    }

    /// Parses an atomicrmw operation.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "xchg" => Self::Xchg,
            "add" => Self::Add,
            "sub" => Self::Sub,
            "and" => Self::And,
            "nand" => Self::Nand,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "max" => Self::Max,
            "min" => Self::Min,
            "umax" => Self::UMax,
            "umin" => Self::UMin,
            "fadd" => Self::FAdd,
            "fsub" => Self::FSub,
            "fmax" => Self::FMax,
            "fmin" => Self::FMin,
            "uinc_wrap" => Self::UIncWrap,
            "udec_wrap" => Self::UDecWrap,
            "usub_cond" => Self::USubCond,
            "usub_sat" => Self::USubSat,
            "fmaximum" => Self::FMaximum,
            "fminimum" => Self::FMinimum,
            "fmaximumnum" => Self::FMaximumNum,
            "fminimumnum" => Self::FMinimumNum,
            _ => return None,
        })
    }

    /// Returns the bitcode encoding.
    pub const fn code(self) -> u64 {
        match self {
            Self::Xchg => 0,
            Self::Add => 1,
            Self::Sub => 2,
            Self::And => 3,
            Self::Nand => 4,
            Self::Or => 5,
            Self::Xor => 6,
            Self::Max => 7,
            Self::Min => 8,
            Self::UMax => 9,
            Self::UMin => 10,
            Self::FAdd => 11,
            Self::FSub => 12,
            Self::FMax => 13,
            Self::FMin => 14,
            Self::UIncWrap => 15,
            Self::UDecWrap => 16,
            Self::USubCond => 17,
            Self::USubSat => 18,
            Self::FMaximum => 19,
            Self::FMinimum => 20,
            Self::FMaximumNum => 21,
            Self::FMinimumNum => 22,
        }
    }

    /// Decodes a bitcode operation.
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::Xchg,
            1 => Self::Add,
            2 => Self::Sub,
            3 => Self::And,
            4 => Self::Nand,
            5 => Self::Or,
            6 => Self::Xor,
            7 => Self::Max,
            8 => Self::Min,
            9 => Self::UMax,
            10 => Self::UMin,
            11 => Self::FAdd,
            12 => Self::FSub,
            13 => Self::FMax,
            14 => Self::FMin,
            15 => Self::UIncWrap,
            16 => Self::UDecWrap,
            17 => Self::USubCond,
            18 => Self::USubSat,
            19 => Self::FMaximum,
            20 => Self::FMinimum,
            21 => Self::FMaximumNum,
            22 => Self::FMinimumNum,
            _ => return None,
        })
    }
}

/// Raw attribute text. Track B preserves attribute spellings instead of
/// reimplementing every LLVM attribute kind in the first slice.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attribute(pub String);

impl fmt::Display for Attribute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One opaque metadata attachment on an instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataAttachment {
    pub kind: String,
    pub node: MetadataId,
}

/// The order C++ gives a value's attachments: `getAllMetadata` sorts them by
/// kind ID. Fixed kinds have the IDs of `llvm/IR/FixedMetadataKinds.def`;
/// custom kinds rank after every fixed kind. A `match` rather than a table
/// search: the reader ranks every attachment it decodes.
pub fn metadata_kind_rank(kind: &str) -> usize {
    match kind {
        "dbg" => 0,
        "tbaa" => 1,
        "prof" => 2,
        "fpmath" => 3,
        "range" => 4,
        "tbaa.struct" => 5,
        "invariant.load" => 6,
        "alias.scope" => 7,
        "noalias" => 8,
        "nontemporal" => 9,
        "llvm.mem.parallel_loop_access" => 10,
        "nonnull" => 11,
        "dereferenceable" => 12,
        "dereferenceable_or_null" => 13,
        "make.implicit" => 14,
        "unpredictable" => 15,
        "invariant.group" => 16,
        "align" => 17,
        "llvm.loop" => 18,
        "type" => 19,
        "section_prefix" => 20,
        "absolute_symbol" => 21,
        "associated" => 22,
        "callees" => 23,
        "irr_loop" => 24,
        "llvm.access.group" => 25,
        "callback" => 26,
        "llvm.preserve.access.index" => 27,
        "vcall_visibility" => 28,
        "noundef" => 29,
        "annotation" => 30,
        "nosanitize" => 31,
        "func_sanitize" => 32,
        "exclude" => 33,
        "memprof" => 34,
        "callsite" => 35,
        "kcfi_type" => 36,
        "pcsections" => 37,
        "DIAssignID" => 38,
        "coro.outside.frame" => 39,
        "mmra" => 40,
        "noalias.addrspace" => 41,
        "callee_type" => 42,
        "nofreeobj" => 43,
        "captures" => 44,
        "alloc_token" => 45,
        "implicit.ref" => 46,
        "nofpclass" => 47,
        "call_target" => 48,
        "inline_history" => 49,
        "elf_section_properties" => 50,
        "guid" => 51,
        "mem.cache_hint" => 52,
        "block.uniformity.profile" => 53,
        "callgraph" => 54,
        "metadata_section_kind" => 55,
        "atomic.ignore.denormal.mode" => 56,
        "flmd" => 57,
        _ => 58,
    }
}

/// Appends an attachment, preserving repeated kinds on global objects.
pub fn append_metadata_attachment(
    attachments: &mut Vec<MetadataAttachment>,
    attachment: MetadataAttachment,
) {
    attachments.push(attachment);
}

/// Inserts an attachment, replacing an earlier node for the same kind.
pub fn set_metadata_attachment(
    attachments: &mut Vec<MetadataAttachment>,
    attachment: MetadataAttachment,
) {
    if let Some(existing) = attachments
        .iter_mut()
        .find(|existing| existing.kind == attachment.kind)
    {
        *existing = attachment;
    } else {
        attachments.push(attachment);
    }
}

/// Merges attachments with last-wins semantics for repeated kinds, matching
/// `Instruction::setMetadata` in LLVM.
pub fn merge_metadata_attachments(
    attachments: &mut Vec<MetadataAttachment>,
    new: impl IntoIterator<Item = MetadataAttachment>,
) {
    // A short list is searched; a long one gets an index by kind, since
    // searching for each attachment was quadratic: 16,000 kinds on one
    // instruction took 200 ms to parse and as long to read.
    const SEARCHED: usize = 16;
    let mut positions: Option<FastHashMap<String, usize>> = None;
    for attachment in new {
        if positions.is_none() && attachments.len() < SEARCHED {
            set_metadata_attachment(attachments, attachment);
            continue;
        }
        let positions = positions.get_or_insert_with(|| {
            let mut positions = FastHashMap::default();
            for (index, existing) in attachments.iter().enumerate() {
                positions.entry(existing.kind.clone()).or_insert(index);
            }
            positions
        });
        if let Some(&index) = positions.get(attachment.kind.as_str()) {
            attachments[index] = attachment;
        } else {
            positions.insert(attachment.kind.clone(), attachments.len());
            attachments.push(attachment);
        }
    }
}

/// One instruction. Its attachments and debug records are kept by its
/// function ([`InstMetadata`]), so an instruction is only its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub kind: InstKind,
}

impl Instruction {
    pub fn new(kind: InstKind) -> Self {
        Self { kind }
    }
}

/// The rare metadata of one instruction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InstExtras {
    /// Attachments other than `!dbg`, in the order they were added.
    metadata: Vec<MetadataAttachment>,
    /// Debug records are printed before this instruction and written after it.
    debug_records: Vec<DebugRecord>,
}

/// The attachment kind of an instruction's debug location.
pub const DEBUG_LOC_KIND: &str = "dbg";

/// The metadata of a function's instructions, by [`InstId`]: the `!dbg`
/// location of each (C++ keeps its `DebugLoc` apart too), and the other
/// attachments and debug records of the few that have them. A function
/// without any pays nothing per instruction; one with some pays eight
/// bytes per instruction, and the instructions with other attachments or
/// debug records hold one [`InstExtras`] each, with no box of their own.
#[derive(Clone, Debug, Default)]
pub struct InstMetadata {
    /// Boxed, so a function whose instructions have no metadata pays one
    /// pointer, not two vectors.
    tables: Option<Box<InstTables>>,
    /// The number of instructions the function expects, which sizes the
    /// slot table when it is first needed.
    expected: u32,
}

#[derive(Clone, Debug, Default)]
struct InstTables {
    /// One slot per instruction, up to the last one that got metadata.
    slots: Vec<InstSlot>,
    /// The extras of the instructions that have them, in the order they
    /// first got some. An instruction keeps its entry, emptied when it is
    /// cleared, so setting and clearing again does not grow the table.
    extras: Vec<InstExtras>,
}

#[derive(Clone, Copy, Debug, Default)]
struct InstSlot {
    debug_loc: Option<MetadataId>,
    /// The instruction's entry in [`InstTables::extras`], plus one.
    extras: Option<NonZeroU32>,
}

/// The metadata of one instruction ([`InstMetadata::get`]), read with one
/// lookup.
#[derive(Clone, Copy, Debug)]
pub struct InstMetadataEntry<'a> {
    /// The `!dbg` attachment.
    pub debug_loc: Option<MetadataId>,
    /// Attachments other than `!dbg`, in the order they were added.
    pub metadata: &'a [MetadataAttachment],
    /// Printed before the instruction and written after it.
    pub debug_records: &'a [DebugRecord],
}

impl<'a> InstMetadataEntry<'a> {
    /// Every attachment as `(kind, node)`, `!dbg` first.
    #[inline]
    pub fn attachments(self) -> impl Iterator<Item = (&'a str, MetadataId)> {
        self.debug_loc
            .map(|node| (DEBUG_LOC_KIND, node))
            .into_iter()
            .chain(
                self.metadata
                    .iter()
                    .map(|attachment| (attachment.kind.as_str(), attachment.node)),
            )
    }

    /// The node of every attachment, `!dbg` first.
    #[inline]
    pub fn nodes(self) -> impl Iterator<Item = MetadataId> {
        self.debug_loc
            .into_iter()
            .chain(self.metadata.iter().map(|attachment| attachment.node))
    }
}

const NO_EXTRAS: &InstExtras = &InstExtras {
    metadata: Vec::new(),
    debug_records: Vec::new(),
};

/// Tables that differ only in how they store the same metadata, such as a
/// missing slot against an empty one, are equal.
impl PartialEq for InstMetadata {
    fn eq(&self, other: &Self) -> bool {
        let len = self.slot_count().max(other.slot_count());
        (0..len).all(|index| self.parts(index) == other.parts(index))
    }
}

impl Eq for InstMetadata {}

impl InstMetadata {
    /// Sizes the slot table for `count` instructions when it is first
    /// needed.
    pub(crate) fn expect(&mut self, count: usize) {
        self.expected = u32::try_from(count).unwrap_or(u32::MAX);
    }

    /// Drops spare capacity, once a function is complete.
    pub(crate) fn shrink_to_fit(&mut self) {
        if let Some(tables) = &mut self.tables {
            tables.slots.shrink_to_fit();
            tables.extras.shrink_to_fit();
        }
    }

    #[inline]
    fn slot_count(&self) -> usize {
        self.tables
            .as_deref()
            .map_or(0, |tables| tables.slots.len())
    }

    /// The instructions that may have metadata, in id order: every later
    /// one has none. Empty for a function without any, so a pass that only
    /// reads or edits metadata costs nothing there. The iterator does not
    /// borrow the table.
    #[inline]
    pub fn ids(&self) -> impl Iterator<Item = InstId> + use<> {
        (0..self.slot_count()).map(|index| InstId::from_raw(index as u32))
    }

    /// The metadata of the instruction in slot `index`.
    #[inline]
    fn parts(&self, index: usize) -> (Option<MetadataId>, &InstExtras) {
        let Some(tables) = self.tables.as_deref() else {
            return (None, NO_EXTRAS);
        };
        let Some(slot) = tables.slots.get(index) else {
            return (None, NO_EXTRAS);
        };
        let extras = slot
            .extras
            .and_then(|entry| tables.extras.get(entry.get() as usize - 1))
            .unwrap_or(NO_EXTRAS);
        (slot.debug_loc, extras)
    }

    #[inline]
    fn extras(&self, id: InstId) -> &InstExtras {
        self.parts(id.index()).1
    }

    /// The slot of `id`, growing the table to reach it.
    #[inline]
    fn slot_mut(&mut self, id: InstId) -> (&mut InstSlot, &mut Vec<InstExtras>) {
        let expected = self.expected as usize;
        let tables = self.tables.get_or_insert_with(Box::default);
        let index = id.index();
        if index >= tables.slots.len() {
            Self::grow(&mut tables.slots, index, expected);
        }
        (&mut tables.slots[index], &mut tables.extras)
    }

    /// Grows `slots` to reach `index`, sizing a new table for `expected`
    /// instructions.
    #[cold]
    #[inline(never)]
    fn grow(slots: &mut Vec<InstSlot>, index: usize, expected: usize) {
        if slots.capacity() == 0 {
            slots.reserve_exact(expected.max(index + 1));
        }
        slots.resize(index + 1, InstSlot::default());
    }

    /// Every piece of metadata of `id`.
    #[inline]
    pub fn get(&self, id: InstId) -> InstMetadataEntry<'_> {
        let (debug_loc, extras) = self.parts(id.index());
        InstMetadataEntry {
            debug_loc,
            metadata: &extras.metadata,
            debug_records: &extras.debug_records,
        }
    }

    /// The `!dbg` attachment.
    #[inline]
    pub fn debug_loc(&self, id: InstId) -> Option<MetadataId> {
        self.tables
            .as_deref()
            .and_then(|tables| tables.slots.get(id.index()))
            .and_then(|slot| slot.debug_loc)
    }

    #[inline]
    pub fn set_debug_loc(&mut self, id: InstId, node: Option<MetadataId>) {
        if node.is_none() && id.index() >= self.slot_count() {
            return;
        }
        self.slot_mut(id).0.debug_loc = node;
    }

    /// Attachments other than `!dbg` (C++ `getAllMetadataOtherThanDebugLoc`).
    #[inline]
    pub fn metadata_other_than_dbg(&self, id: InstId) -> &[MetadataAttachment] {
        &self.extras(id).metadata
    }

    /// Every attachment as owned values, `!dbg` first, as C++
    /// `getAllMetadata` orders them.
    pub fn all_metadata(&self, id: InstId) -> Vec<MetadataAttachment> {
        let (debug_loc, extras) = self.parts(id.index());
        let mut all = Vec::with_capacity(extras.metadata.len() + 1);
        if let Some(node) = debug_loc {
            all.push(MetadataAttachment {
                kind: DEBUG_LOC_KIND.to_string(),
                node,
            });
        }
        all.extend_from_slice(&extras.metadata);
        all
    }

    /// Every attachment as `(kind, node)`, `!dbg` first, without allocating.
    #[inline]
    pub fn attachments(&self, id: InstId) -> impl Iterator<Item = (&str, MetadataId)> + '_ {
        self.get(id).attachments()
    }

    /// The node of every attachment, `!dbg` first.
    #[inline]
    pub fn metadata_nodes(&self, id: InstId) -> impl Iterator<Item = MetadataId> + '_ {
        self.get(id).nodes()
    }

    /// Whether the instruction has any attachment, `!dbg` included.
    #[inline]
    pub fn has_metadata(&self, id: InstId) -> bool {
        let (debug_loc, extras) = self.parts(id.index());
        debug_loc.is_some() || !extras.metadata.is_empty()
    }

    /// Replaces every attachment. A `!dbg` entry becomes the debug location;
    /// with none, the debug location is cleared.
    #[inline]
    pub fn set_metadata(&mut self, id: InstId, mut attachments: Vec<MetadataAttachment>) {
        let debug_loc = attachments
            .iter()
            .position(|attachment| attachment.kind == DEBUG_LOC_KIND)
            .map(|index| attachments.remove(index).node);
        self.set_debug_loc(id, debug_loc);
        self.set_metadata_other_than_dbg(id, attachments);
    }

    /// Merges attachments in, each replacing an earlier one of its kind
    /// ([`merge_metadata_attachments`]); a `!dbg` entry sets the location.
    /// Merges in place, so many records for one instruction stay linear.
    pub fn merge_metadata(&mut self, id: InstId, attachments: Vec<MetadataAttachment>) {
        let mut rest = Vec::with_capacity(attachments.len());
        for attachment in attachments {
            if attachment.kind == DEBUG_LOC_KIND {
                self.set_debug_loc(id, Some(attachment.node));
            } else {
                rest.push(attachment);
            }
        }
        if !rest.is_empty()
            && let Some(extras) = self.extras_mut(id)
        {
            merge_metadata_attachments(&mut extras.metadata, rest);
        }
    }

    /// Replaces the attachments other than `!dbg`, which stays as it is.
    #[inline]
    pub fn set_metadata_other_than_dbg(
        &mut self,
        id: InstId,
        attachments: Vec<MetadataAttachment>,
    ) {
        debug_assert!(
            attachments
                .iter()
                .all(|attachment| attachment.kind != DEBUG_LOC_KIND)
        );
        if attachments.is_empty() && self.extras(id).metadata.is_empty() {
            return;
        }
        if let Some(extras) = self.extras_mut(id) {
            extras.metadata = attachments;
        }
    }

    /// Applies `remap` to the node of every attachment, `!dbg` included,
    /// and to every metadata operand of the debug records before `id`: a
    /// record may name a node that parsing or uniquing later redirects.
    pub fn remap_metadata(&mut self, id: InstId, mut remap: impl FnMut(MetadataId) -> MetadataId) {
        if id.index() >= self.slot_count() {
            return;
        }
        let (slot, extras) = self.slot_mut(id);
        if let Some(node) = slot.debug_loc.as_mut() {
            *node = remap(*node);
        }
        if let Some(extras) = slot
            .extras
            .and_then(|entry| extras.get_mut(entry.get() as usize - 1))
        {
            for attachment in &mut extras.metadata {
                attachment.node = remap(attachment.node);
            }
            for record in &mut extras.debug_records {
                record.remap_metadata_refs(&mut remap);
            }
        }
    }

    #[inline]
    pub fn debug_records(&self, id: InstId) -> &[DebugRecord] {
        &self.extras(id).debug_records
    }

    #[inline]
    pub fn set_debug_records(&mut self, id: InstId, records: Vec<DebugRecord>) {
        if records.is_empty() && self.extras(id).debug_records.is_empty() {
            return;
        }
        if let Some(extras) = self.extras_mut(id) {
            extras.debug_records = records;
        }
    }

    /// Appends one debug record, in place, so attaching records one at a
    /// time stays linear in their number.
    pub fn push_debug_record(&mut self, id: InstId, record: DebugRecord) {
        if let Some(extras) = self.extras_mut(id) {
            extras.debug_records.push(record);
        }
    }

    /// Drops every attachment and debug record of `id`.
    pub fn clear(&mut self, id: InstId) {
        if id.index() >= self.slot_count() {
            return;
        }
        let (slot, extras) = self.slot_mut(id);
        slot.debug_loc = None;
        if let Some(extras) = slot
            .extras
            .and_then(|entry| extras.get_mut(entry.get() as usize - 1))
        {
            *extras = InstExtras::default();
        }
    }

    /// The extras of `id`, giving it an entry if it has none. The setters
    /// return early when they store nothing and there is no entry: the
    /// readers and the parser clear every instruction's attachments and
    /// records, and that must not allocate. `None` only once a function
    /// has more than `u32::MAX` entries, which no instruction id reaches.
    fn extras_mut(&mut self, id: InstId) -> Option<&mut InstExtras> {
        let (slot, extras) = self.slot_mut(id);
        let entry = match slot.extras {
            Some(entry) => entry,
            None => {
                let entry = u32::try_from(extras.len())
                    .ok()
                    .and_then(|len| len.checked_add(1))
                    .and_then(NonZeroU32::new)?;
                // Few instructions have extras, and a 48-byte entry would
                // otherwise start at a capacity of four.
                if extras.len() == extras.capacity() {
                    extras.reserve_exact(extras.len().max(1));
                }
                extras.push(InstExtras::default());
                slot.extras = Some(entry);
                entry
            }
        };
        extras.get_mut(entry.get() as usize - 1)
    }
}

/// Clause kind on a legacy `landingpad` instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandingPadClause {
    Catch,
    Filter,
}

/// One operand bundle attached to a call-like instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperandBundle {
    pub tag: String,
    pub inputs: Vec<Operand>,
}

/// Shared payload for `call`, `callbr`, and `invoke`.
///
/// The three instructions share most fields, but `call` is much more common.
/// Boxing this payload keeps `InstKind` small enough that the per-instruction
/// arena stays cache-friendly and does not double in capacity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallData {
    pub ret_ty: TypeId,
    pub fn_ty: TypeId,
    pub callee: Operand,
    pub args: Vec<Operand>,
    pub arg_attrs: Vec<Arc<Vec<Attribute>>>,
    pub fastmath: FastMath,
    pub calling_conv: u32,
    pub operand_bundles: Vec<OperandBundle>,
    pub ret_attrs: Arc<Vec<Attribute>>,
    pub attrs: Arc<Vec<Attribute>>,
    pub attr_group: Option<u32>,
}

/// Payload for a `catchswitch` instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatchSwitchData {
    pub parent_pad: Option<Operand>,
    pub handlers: Vec<BlockId>,
    pub unwind_dest: Option<BlockId>,
}

/// Payload for a `cmpxchg` instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmpXchgData {
    pub ptr: Operand,
    pub cmp: Operand,
    pub new: Operand,
    pub align: Alignment,
    pub volatile: bool,
    pub success: AtomicOrdering,
    pub failure: AtomicOrdering,
    pub syncscope: SyncScope,
    pub weak: bool,
}

/// Payload for an `insertvalue` instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsertValueData {
    pub aggregate: Operand,
    pub value: Operand,
    pub indices: AggregateIndices,
}

/// Instruction payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstKind {
    Binary {
        op: BinOp,
        flags: IntFlags,
        fastmath: FastMath,
        lhs: Operand,
        rhs: Operand,
    },
    FNeg {
        flags: FastMath,
        value: Operand,
    },
    ICmp {
        pred: IcmpPred,
        samesign: bool,
        lhs: Operand,
        rhs: Operand,
    },
    FCmp {
        pred: FcmpPred,
        flags: FastMath,
        lhs: Operand,
        rhs: Operand,
    },
    Alloca {
        elem_ty: TypeId,
        count: Option<Operand>,
        align: Alignment,
        inalloca: bool,
        swifterror: bool,
        addrspace: u32,
    },
    Load {
        ty: TypeId,
        ptr: Operand,
        align: Alignment,
        volatile: bool,
        ordering: AtomicOrdering,
        syncscope: SyncScope,
    },
    Store {
        value: Operand,
        ptr: Operand,
        align: Alignment,
        volatile: bool,
        ordering: AtomicOrdering,
        syncscope: SyncScope,
    },
    AtomicRmw {
        op: AtomicRmwOp,
        elementwise: bool,
        ptr: Operand,
        value: Operand,
        align: Alignment,
        volatile: bool,
        ordering: AtomicOrdering,
        syncscope: SyncScope,
    },
    CmpXchg {
        data: Box<CmpXchgData>,
    },
    Gep {
        flags: u8,
        source_ty: TypeId,
        ptr: Operand,
        indices: Box<[GepIndex]>,
    },
    Call {
        tail: TailKind,
        data: Box<CallData>,
    },
    CallBr {
        data: Box<CallData>,
        default_dest: BlockId,
        indirect_dests: Box<[BlockId]>,
    },
    Invoke {
        data: Box<CallData>,
        normal_dest: BlockId,
        unwind_dest: BlockId,
    },
    LandingPad {
        ty: TypeId,
        cleanup: bool,
        clauses: Vec<(LandingPadClause, Operand)>,
    },
    Resume {
        value: Operand,
    },
    CatchSwitch {
        data: Box<CatchSwitchData>,
    },
    CatchPad {
        parent_pad: Option<Operand>,
        args: Box<[Operand]>,
    },
    CleanupPad {
        parent_pad: Option<Operand>,
        args: Box<[Operand]>,
    },
    CatchRet {
        catch_pad: Operand,
        successor: BlockId,
    },
    CleanupRet {
        cleanup_pad: Operand,
        unwind_dest: Option<BlockId>,
    },
    Phi {
        incoming: Vec<(Operand, BlockId)>,
        fastmath: FastMath,
    },
    Select {
        cond: Operand,
        on_true: Operand,
        on_false: Operand,
        fastmath: FastMath,
    },
    Cast {
        op: CastOp,
        value: Operand,
        to: TypeId,
        flags: u32,
    },
    Ret {
        value: Option<Operand>,
    },
    Br {
        dest: BlockId,
    },
    CondBr {
        cond: Operand,
        then_block: BlockId,
        else_block: BlockId,
    },
    Switch {
        value: Operand,
        default: BlockId,
        cases: Box<[(ConstId, BlockId)]>,
    },
    ExtractValue {
        aggregate: Operand,
        indices: AggregateIndices,
    },
    InsertValue {
        data: Box<InsertValueData>,
    },
    ExtractElement {
        vector: Operand,
        index: Operand,
    },
    InsertElement {
        vector: Operand,
        value: Operand,
        index: Operand,
    },
    ShuffleVector {
        first: Operand,
        second: Operand,
        mask: Operand,
    },
    Freeze {
        value: Operand,
    },
    Fence {
        ordering: AtomicOrdering,
        syncscope: SyncScope,
    },
    VaArg {
        list: Operand,
        ty: TypeId,
    },
    IndirectBr {
        address: Operand,
        destinations: Box<[BlockId]>,
    },
    Unreachable,
}

impl InstKind {
    /// Returns true when the instruction ends a basic block.
    pub const fn is_terminator(&self) -> bool {
        matches!(
            self,
            Self::Ret { .. }
                | Self::Br { .. }
                | Self::CondBr { .. }
                | Self::Switch { .. }
                | Self::IndirectBr { .. }
                | Self::CallBr { .. }
                | Self::Invoke { .. }
                | Self::Resume { .. }
                | Self::CatchSwitch { .. }
                | Self::CatchRet { .. }
                | Self::CleanupRet { .. }
                | Self::Unreachable
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEBUG_LOC_KIND, InstId, InstKind, InstMetadata, Instruction, MetadataAttachment,
        merge_metadata_attachments, set_metadata_attachment,
    };
    use crate::debug::{DebugRecord, DebugRecordKind};
    use crate::module::MetadataId;

    #[test]
    fn inst_metadata_stores_only_what_instructions_have() {
        let attachment = |kind: &str, node: u32| MetadataAttachment {
            kind: kind.to_string(),
            node: MetadataId::from_raw(node),
        };
        let id = InstId::from_raw(3);
        let mut table = InstMetadata::default();
        // Clearing what is not there allocates nothing.
        table.set_metadata(id, Vec::new());
        table.set_debug_records(id, Vec::new());
        table.set_debug_loc(InstId::from_raw(9), None);
        table.clear(id);
        assert!(table.tables.is_none());

        // Setting and clearing one instruction again and again reuses its
        // entry.
        for round in 0..3 {
            table.set_metadata(
                id,
                vec![attachment("tbaa", round), attachment(DEBUG_LOC_KIND, 1)],
            );
            table.set_debug_records(id, vec![DebugRecord::new(DebugRecordKind::Value)]);
            assert_eq!(table.debug_loc(id), Some(MetadataId::from_raw(1)));
            assert_eq!(
                table.metadata_other_than_dbg(id),
                [attachment("tbaa", round)]
            );
            assert_eq!(table.debug_records(id).len(), 1);
            assert_eq!(table.all_metadata(id)[0].kind, DEBUG_LOC_KIND);
            table.clear(id);
            assert!(!table.has_metadata(id));
            assert!(table.debug_records(id).is_empty());
        }
        let tables = table.tables.as_deref().expect("tables");
        assert_eq!((tables.slots.len(), tables.extras.len()), (4, 1));
        // A cleared table equals one that never had metadata.
        assert_eq!(table, InstMetadata::default());

        let other = InstId::from_raw(1);
        table.set_debug_loc(other, Some(MetadataId::from_raw(5)));
        table.merge_metadata(other, vec![attachment("prof", 6)]);
        table.merge_metadata(other, vec![attachment("prof", 7)]);
        table.remap_metadata(other, |node| {
            MetadataId::from_raw(node.index() as u32 + 100)
        });
        assert_eq!(
            table.attachments(other).collect::<Vec<_>>(),
            [
                (DEBUG_LOC_KIND, MetadataId::from_raw(105)),
                ("prof", MetadataId::from_raw(107))
            ]
        );
        assert_ne!(table, InstMetadata::default());
    }

    #[test]
    fn merging_a_long_list_matches_setting_one_at_a_time() {
        let attachment = |kind: usize, node: u32| MetadataAttachment {
            kind: format!("k{kind}"),
            node: MetadataId::from_raw(node),
        };
        // A kind twice at the start (as on a global object), then more
        // kinds than are searched, with repeats that replace earlier nodes.
        let start = vec![attachment(0, 0), attachment(1, 1), attachment(0, 2)];
        let new: Vec<MetadataAttachment> = (0..100)
            .map(|index| attachment(index % 40, 10 + index as u32))
            .collect();
        let mut merged = start.clone();
        merge_metadata_attachments(&mut merged, new.clone());
        let mut one_at_a_time = start;
        for attachment in new {
            set_metadata_attachment(&mut one_at_a_time, attachment);
        }
        assert_eq!(merged, one_at_a_time);
        assert_eq!(merged.len(), 41);
        assert_eq!(merged[0], attachment(0, 90));
        assert_eq!(merged[2], attachment(0, 2));
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn instruction_layout_stays_compact() {
        // Every function stores one of these per instruction: a variant
        // that grows `InstKind` grows every module. Metadata lives in the
        // function's `InstMetadata`, so an instruction is its kind alone.
        assert_eq!(core::mem::size_of::<InstKind>(), 32);
        assert_eq!(core::mem::size_of::<Instruction>(), 32);
        assert_eq!(core::mem::size_of::<Option<MetadataId>>(), 4);
    }
}
