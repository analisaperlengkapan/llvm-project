//! Instructions and their operand shapes.

use core::fmt;
use core::num::NonZeroU64;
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

/// Integer binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// One instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub kind: InstKind,
    /// The `!dbg` attachment, kept apart as C++ keeps its `DebugLoc`: in a
    /// module with debug information most instructions have one and no
    /// other attachment, and here it costs four bytes and no allocation.
    debug_loc: Option<MetadataId>,
    /// Attachments other than `!dbg`, and debug records. Both are rare, so
    /// they share one box and the instruction stays at 48 bytes.
    extras: Option<Box<InstExtras>>,
}

/// The rare parts of an [`Instruction`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InstExtras {
    /// Attachments other than `!dbg`, in the order they were added.
    metadata: Vec<MetadataAttachment>,
    /// Debug records are printed before this instruction and written after it.
    debug_records: Vec<DebugRecord>,
}

/// The attachment kind of an instruction's debug location.
pub const DEBUG_LOC_KIND: &str = "dbg";

impl Instruction {
    pub fn new(kind: InstKind) -> Self {
        Self {
            kind,
            debug_loc: None,
            extras: None,
        }
    }

    /// The `!dbg` attachment.
    #[inline]
    pub fn debug_loc(&self) -> Option<MetadataId> {
        self.debug_loc
    }

    #[inline]
    pub fn set_debug_loc(&mut self, node: Option<MetadataId>) {
        self.debug_loc = node;
    }

    /// Attachments other than `!dbg` (C++ `getAllMetadataOtherThanDebugLoc`).
    #[inline]
    pub fn metadata_other_than_dbg(&self) -> &[MetadataAttachment] {
        self.extras
            .as_deref()
            .map(|extras| extras.metadata.as_slice())
            .unwrap_or(&[])
    }

    /// Every attachment as owned values, `!dbg` first, as C++
    /// `getAllMetadata` orders them.
    pub fn all_metadata(&self) -> Vec<MetadataAttachment> {
        let rest = self.metadata_other_than_dbg();
        let mut all = Vec::with_capacity(rest.len() + 1);
        if let Some(node) = self.debug_loc {
            all.push(MetadataAttachment {
                kind: DEBUG_LOC_KIND.to_string(),
                node,
            });
        }
        all.extend_from_slice(rest);
        all
    }

    /// Every attachment as `(kind, node)`, `!dbg` first, without allocating.
    #[inline]
    pub fn attachments(&self) -> impl Iterator<Item = (&str, MetadataId)> + '_ {
        self.debug_loc
            .map(|node| (DEBUG_LOC_KIND, node))
            .into_iter()
            .chain(
                self.metadata_other_than_dbg()
                    .iter()
                    .map(|attachment| (attachment.kind.as_str(), attachment.node)),
            )
    }

    /// The node of every attachment, `!dbg` first.
    #[inline]
    pub fn metadata_nodes(&self) -> impl Iterator<Item = MetadataId> + '_ {
        self.debug_loc.into_iter().chain(
            self.metadata_other_than_dbg()
                .iter()
                .map(|attachment| attachment.node),
        )
    }

    /// Whether the instruction has any attachment, `!dbg` included.
    #[inline]
    pub fn has_metadata(&self) -> bool {
        self.debug_loc.is_some() || !self.metadata_other_than_dbg().is_empty()
    }

    /// Replaces every attachment. A `!dbg` entry becomes the debug location;
    /// with none, the debug location is cleared.
    #[inline]
    pub fn set_metadata(&mut self, mut attachments: Vec<MetadataAttachment>) {
        self.debug_loc = attachments
            .iter()
            .position(|attachment| attachment.kind == DEBUG_LOC_KIND)
            .map(|index| attachments.remove(index).node);
        self.set_metadata_other_than_dbg(attachments);
    }

    /// Merges attachments in, each replacing an earlier one of its kind
    /// ([`merge_metadata_attachments`]); a `!dbg` entry sets the location.
    /// Merges in place, so many records for one instruction stay linear.
    pub fn merge_metadata(&mut self, attachments: Vec<MetadataAttachment>) {
        let mut rest = Vec::with_capacity(attachments.len());
        for attachment in attachments {
            if attachment.kind == DEBUG_LOC_KIND {
                self.debug_loc = Some(attachment.node);
            } else {
                rest.push(attachment);
            }
        }
        if !rest.is_empty() {
            self.update_extras(|extras| merge_metadata_attachments(&mut extras.metadata, rest));
        }
    }

    /// Replaces the attachments other than `!dbg`, which stays as it is.
    #[inline]
    pub fn set_metadata_other_than_dbg(&mut self, attachments: Vec<MetadataAttachment>) {
        debug_assert!(
            attachments
                .iter()
                .all(|attachment| attachment.kind != DEBUG_LOC_KIND)
        );
        if attachments.is_empty() && self.extras.is_none() {
            return;
        }
        self.update_extras(|extras| extras.metadata = attachments);
    }

    /// Applies `remap` to the node of every attachment, `!dbg` included.
    pub fn remap_metadata(&mut self, mut remap: impl FnMut(MetadataId) -> MetadataId) {
        if let Some(node) = self.debug_loc.as_mut() {
            *node = remap(*node);
        }
        if let Some(extras) = self.extras.as_mut() {
            for attachment in &mut extras.metadata {
                attachment.node = remap(attachment.node);
            }
        }
    }

    #[inline]
    pub fn debug_records(&self) -> &[DebugRecord] {
        self.extras
            .as_deref()
            .map(|extras| extras.debug_records.as_slice())
            .unwrap_or(&[])
    }

    #[inline]
    pub fn set_debug_records(&mut self, records: Vec<DebugRecord>) {
        if records.is_empty() && self.extras.is_none() {
            return;
        }
        self.update_extras(|extras| extras.debug_records = records);
    }

    /// Applies `update` to the extras, then drops them once both parts are
    /// empty, so an instruction without attachments or records has no box.
    /// The setters return early when they store nothing and there is no
    /// box: the readers and the parser clear every instruction's
    /// attachments and records, and that must not allocate.
    fn update_extras(&mut self, update: impl FnOnce(&mut InstExtras)) {
        let extras = self.extras.get_or_insert_with(Box::default);
        update(extras);
        if extras.metadata.is_empty() && extras.debug_records.is_empty() {
            self.extras = None;
        }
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
    pub indices: Vec<u32>,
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
        indices: Box<[u32]>,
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
        InstKind, Instruction, MetadataAttachment, merge_metadata_attachments,
        set_metadata_attachment,
    };
    use crate::module::MetadataId;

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
        assert!(
            core::mem::size_of::<InstKind>() <= 48,
            "InstKind is {} bytes",
            core::mem::size_of::<InstKind>()
        );
        assert!(core::mem::size_of::<Instruction>() <= 64);
    }
}
