//! Intrinsics of older LLVM versions that C++ upgrades and this port does not
//! yet.
//!
//! `UpgradeIntrinsicFunction` of `llvm/lib/IR/AutoUpgrade.cpp` replaces old
//! names and old signatures when it reads a module, so neither is an error.
//! The passes in `parser.rs`, `nvvm.rs` and `sve.rs` port a part of it. What
//! they leave has to stay accepted, and this module says which that is.

use crate::intrinsic_types::Intrinsic;
use crate::ty::{FloatKind, Type, TypeId, TypeTable};

/// Names that C++ upgrades whatever the type, without the target-specific
/// ones. Each stands for all names that start with it.
const UPGRADED_NAMES: &[&str] = &[
    "llvm.dbg.addr",
    "llvm.strip.invariant.group",
    "llvm.vector.splice",
];

/// What follows `llvm.vp.` in the vector-predicated operations that C++
/// replaces with the plain ones.
const UPGRADED_VP_NAMES: &[&str] = &[
    "abs",
    "add",
    "and",
    "ashr",
    "bitreverse",
    "bswap",
    "ceil",
    "copysign",
    "ctlz",
    "ctpop",
    "cttz",
    "fabs",
    "fadd",
    "fcmp",
    "fdiv",
    "floor",
    "fma",
    "fmul",
    "fneg",
    "fpext",
    "fptosi",
    "fptoui",
    "fptrunc",
    "frem",
    "fshl",
    "fshr",
    "fsub",
    "icmp",
    "inttoptr",
    "is.fpclass",
    "llrint",
    "lrint",
    "lshr",
    "maximum",
    "maxnum",
    "minimum",
    "minnum",
    "mul",
    "nearbyint",
    "or",
    "ptrtoint",
    "rint",
    "round",
    "sadd.sat",
    "select",
    "sext",
    "shl",
    "sitofp",
    "smax",
    "smin",
    "sqrt",
    "ssub.sat",
    "sub",
    "trunc",
    "uadd.sat",
    "uitofp",
    "umax",
    "umin",
    "usub.sat",
    "xor",
    "zext",
];

/// The compress and expand intrinsics had one name per type, such as
/// `compress.w.128`, before they had an overload type.
fn is_old_x86_mask_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("llvm.x86.avx512.mask.") else {
        return false;
    };
    let kind = rest
        .strip_prefix("compress.")
        .or_else(|| rest.strip_prefix("expand."));
    kind.is_some_and(|kind| {
        kind.starts_with(['b', 'd', 'p', 'q', 'w'])
            || kind.starts_with("store.")
            || kind.starts_with("load.")
    })
}

/// Old names under one that is an intrinsic now: `fma.rz.ftz.f` had its
/// rounding and its type in the name (`getNVVMFPArithUpgrade`), and
/// `mbarrier.init` had no layout.
fn is_old_nvvm_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("llvm.nvvm.") else {
        return false;
    };
    if matches!(rest, "mbarrier.init" | "mbarrier.init.shared") {
        return true;
    }
    let Some((modifiers, ty)) = rest
        .strip_prefix("fma.")
        .and_then(|rest| rest.rsplit_once('.'))
    else {
        return false;
    };
    let is_nearest = modifiers.starts_with("rn");
    let Some(modifiers) = ["rn", "rz", "rm", "rp"]
        .iter()
        .find_map(|rounding| modifiers.strip_prefix(rounding))
    else {
        return false;
    };
    let (is_ftz, modifiers) = match modifiers.strip_prefix(".ftz") {
        Some(rest) => (true, rest),
        None => (false, modifiers),
    };
    match (ty, modifiers) {
        ("f", "" | ".sat") => true,
        ("d", "") => !is_ftz,
        ("f16" | "f16x2", "" | ".sat" | ".relu") => is_nearest,
        ("bf16" | "bf16x2", "" | ".relu") => is_nearest && !is_ftz,
        _ => false,
    }
}

/// Whether a name that is no intrinsic any more is one that C++ upgrades.
pub(crate) fn is_upgraded_name(name: &str) -> bool {
    match name.strip_prefix("llvm.vp.") {
        Some(operation) => {
            !operation.starts_with("cttz.elts")
                && UPGRADED_VP_NAMES
                    .iter()
                    .any(|prefix| operation.starts_with(prefix))
        }
        None => UPGRADED_NAMES.iter().any(|prefix| name.starts_with(prefix)),
    }
}

/// Whether C++ upgrades a function of type `ty` that has `name`, the name of
/// `intrinsic`, and a type that is no signature of it.
pub(crate) fn is_upgraded_signature(
    types: &TypeTable,
    intrinsic: Intrinsic,
    name: &str,
    ty: TypeId,
) -> bool {
    let Type::Function { ret, params, .. } = types.get(ty) else {
        return false;
    };
    let old = OldSignature {
        types,
        ret: *ret,
        params,
    };
    if intrinsic
        .default_arguments()
        .is_some_and(|(needed, all)| (needed..all).contains(&params.len()))
    {
        return true;
    }
    let base = intrinsic.base_name();
    let Some((target, rest)) = base
        .strip_prefix("llvm.")
        .and_then(|rest| rest.split_once('.'))
    else {
        return false;
    };
    match target {
        "aarch64" => old.is_aarch64(rest),
        "amdgcn" => old.is_amdgcn(rest),
        "arm" => rest == "mve.vctp64" && old.vector_len(old.ret) == Some(4),
        "coro" => matches!(rest, "end" | "end.async") && old.is_int(Some(old.ret), 1),
        // Debug records replace every call, whatever its type.
        "dbg" => matches!(rest, "assign" | "declare" | "label" | "value"),
        // An older upgrade made this declaration by mistake.
        "lifetime" => name.strip_prefix(base) == Some(".i64") && params.len() == 1,
        // The alignment was an argument.
        "masked" => matches!(rest, "load" | "gather" | "store" | "scatter") && params.len() == 4,
        "nvvm" => is_old_nvvm_name(name) || old.is_nvvm(rest),
        "riscv" => old.is_riscv(rest),
        "x86" => is_old_x86_mask_name(name) || old.is_x86(rest),
        _ => false,
    }
}

/// The type of a function whose name an intrinsic still has.
struct OldSignature<'a> {
    types: &'a TypeTable,
    ret: TypeId,
    params: &'a [TypeId],
}

impl OldSignature<'_> {
    fn param(&self, index: usize) -> Option<TypeId> {
        self.params.get(index).copied()
    }

    /// The parameter `index` places before the end.
    fn param_from_end(&self, index: usize) -> Option<TypeId> {
        self.params.iter().rev().nth(index).copied()
    }

    fn is_int(&self, ty: Option<TypeId>, bits: u32) -> bool {
        ty.is_some_and(|ty| matches!(self.types.get(ty), Type::Int(width) if *width == bits))
    }

    fn is_shared_pointer(&self, ty: Option<TypeId>) -> bool {
        ty.is_some_and(|ty| matches!(self.types.get(ty), Type::Pointer(3)))
    }

    fn vector_len(&self, ty: TypeId) -> Option<u32> {
        match self.types.get(ty) {
            Type::Vector { len, .. } => Some(*len),
            _ => None,
        }
    }

    fn scalar(&self, ty: TypeId) -> &Type {
        match self.types.get(ty) {
            Type::Vector { elem, .. } => self.types.get(*elem),
            other => other,
        }
    }

    fn is_scalar_int(&self, ty: Option<TypeId>, bits: u32) -> bool {
        ty.is_some_and(|ty| matches!(self.scalar(ty), Type::Int(width) if *width == bits))
    }

    fn is_svcount(&self, ty: Option<TypeId>) -> bool {
        ty.is_some_and(
            |ty| matches!(self.types.get(ty), Type::Target { name, .. } if &**name == "aarch64.svcount"),
        )
    }

    fn is_aarch64(&self, name: &str) -> bool {
        match name {
            "sve.convert.from.svbool" => self.is_svcount(Some(self.ret)),
            "sve.convert.to.svbool" => self.is_svcount(self.param(0)),
            _ => false,
        }
    }

    fn is_amdgcn(&self, name: &str) -> bool {
        match name {
            "asyncmark" => self.params.is_empty(),
            "wait.asyncmark" => self.params.len() == 1,
            _ => false,
        }
    }

    fn is_riscv(&self, name: &str) -> bool {
        let returns_i64 = self.is_int(Some(self.ret), 64);
        match name {
            "aes32dsi" | "aes32dsmi" | "aes32esi" | "aes32esmi" => !self.is_int(self.param(2), 32),
            "sm4ks" | "sm4ed" => !self.is_int(self.param(2), 32) || returns_i64,
            "sha256sig0" | "sha256sig1" | "sha256sum0" | "sha256sum1" | "sm3p0" | "sm3p1" => {
                returns_i64
            }
            _ => false,
        }
    }

    fn is_nvvm(&self, name: &str) -> bool {
        if let Some(copy) = name.strip_prefix("cp.async.bulk.") {
            // Each has its flags at the end, where the new signature has i32.
            return if copy.contains(".override.") {
                false
            } else if copy == "shared.cta.to.cluster" {
                self.is_shared_pointer(self.param(0))
            } else if copy == "global.to.shared.cta" {
                self.is_int(self.param(5), 1)
            } else if copy == "global.to.shared.cluster" {
                self.is_int(self.param_from_end(0), 1) && self.is_int(self.param_from_end(3), 16)
            } else if copy.starts_with("tensor.g2s.cta.") {
                self.is_int(self.param_from_end(0), 1)
            } else if copy.starts_with("tensor.g2s.") {
                self.is_int(self.param_from_end(1), 1)
            } else {
                false
            };
        }
        if name.starts_with("mbarrier.") && name.ends_with(".space.cluster") {
            return self.params.len() == 2;
        }
        if name == "mapa.shared.cluster" {
            return self.is_shared_pointer(Some(self.ret));
        }
        // bfloat operands were integers of the same size.
        let is_bf16 = ["fmax.", "fmin.", "neg."]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && (name.ends_with("bf16") || name.ends_with("bf16x2"));
        is_bf16
            && std::iter::once(&self.ret)
                .chain(self.params)
                .all(|&ty| matches!(self.scalar(ty), Type::Int(_)))
    }

    fn is_x86(&self, name: &str) -> bool {
        match name {
            "rdtscp" => !self.params.is_empty(),
            "sse41.ptestc" | "sse41.ptestz" | "sse41.ptestnzc" => self.param(0).is_some_and(|ty| {
                self.vector_len(ty) == Some(4)
                    && matches!(self.scalar(ty), Type::Float(FloatKind::Float))
            }),
            // The immediate was i32.
            "sse41.insertps" | "sse41.dppd" | "sse41.dpps" | "sse41.mpsadbw" | "avx.dp.ps.256"
            | "avx2.mpsadbw" => self.is_int(self.param_from_end(0), 32),
            "xop.vfrcz.ss" | "xop.vfrcz.sd" => self.params.len() == 2,
            _ => {
                if name.starts_with("xop.vpermil2") {
                    self.param(2)
                        .is_some_and(|ty| matches!(self.scalar(ty), Type::Float(_)))
                } else if name.starts_with("avx512.mask.cmp.p") {
                    self.vector_len(self.ret).is_none()
                } else if name.starts_with("avx512bf16.dpbf16ps.") {
                    self.is_scalar_int(self.param(1), 32)
                } else if name.starts_with("avx512bf16.") {
                    self.is_scalar_int(Some(self.ret), 16)
                } else if ["avx512.vpdp", "avx2.vpdp", "avx10.vpdp"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                {
                    self.is_scalar_int(self.param(1), 32) && self.is_scalar_int(self.param(2), 32)
                } else {
                    false
                }
            }
        }
    }
}

/// The overload types that `UpgradeIntrinsicFunction` takes from an old
/// declaration for the new one. `None` for one that it does not upgrade, or
/// whose calls need more than a new declaration here.
pub(crate) fn replacement_overloads(
    types: &mut TypeTable,
    name: &str,
    ret: TypeId,
    params: &[TypeId],
) -> Option<Vec<TypeId>> {
    let param = |index: usize| params.get(index).copied();
    let name = name.strip_prefix("llvm.")?;
    let is_one_of = |names: &[&str]| names.iter().any(|prefix| name.starts_with(prefix));
    if name.starts_with("flt.rounds") {
        return Some(Vec::new());
    }
    if name == "var.annotation" || name.starts_with("ptr.annotation.") {
        return (params.len() == 4).then(|| params[..2].to_vec());
    }
    if name.starts_with("objectsize.") {
        return matches!(params.len(), 2 | 3).then(|| vec![ret, params[0]]);
    }
    if is_one_of(&["memcpy.", "memmove."]) {
        return (params.len() == 5).then(|| params[..3].to_vec());
    }
    if name.starts_with("memset.") {
        return (params.len() == 5).then(|| vec![params[0], params[2]]);
    }
    if is_one_of(&[
        "arm.neon.vclz.",
        "arm.neon.vcnt.",
        "invariant.group.barrier",
    ]) {
        return Some(vec![param(0)?]);
    }
    if name == "amdgcn.alignbit"
        || is_one_of(&[
            "aarch64.sve.rev.nxv",
            "aarch64.thread.pointer",
            "arm.thread.pointer",
            "experimental.stepvector.",
            "wasm.fma.",
            "wasm.fms.",
            "wasm.laneselect.",
        ])
    {
        return Some(vec![ret]);
    }
    if name.starts_with("amdgcn.ldexp.") {
        return Some(vec![ret, param(1)?]);
    }
    if name.starts_with("wasm.dot.i8x16.i7x16.") {
        return Some(Vec::new());
    }
    let neon = name
        .strip_prefix("aarch64.neon.")
        .or(name.strip_prefix("arm.neon."));
    if matches!(neon, Some("bfdot.v2f32.v8i8" | "bfdot.v4f32.v16i8")) {
        let (_, len, _) = types.vector_info(ret)?;
        let bfloat = types.float(FloatKind::BFloat);
        return Some(vec![ret, types.vector(bfloat, len.checked_mul(2)?, false)]);
    }
    if let Some(operation) = neon.and_then(|name| name.strip_suffix(".v4f32.v16i8"))
        && matches!(operation, "bfmmla" | "bfmlalb" | "bfmlalt")
    {
        return Some(Vec::new());
    }
    if name.starts_with("aarch64.neon.addp") {
        let elem = types.vector_element(ret)?;
        let is_old = params.len() == 2 && matches!(types.get(elem), Type::Float(_));
        return is_old.then(|| vec![ret]);
    }
    if name == "coro.end" {
        // The calls of one that returns an i1 stay as they are.
        let is_old = params.len() == 2 && !matches!(types.get(ret), Type::Int(1));
        return is_old.then(Vec::new);
    }
    if name.starts_with("x86.sse41.ptest") {
        let (elem, len, scalable) = types.vector_info(param(0)?)?;
        let is_old = (len, scalable) == (4, false)
            && matches!(types.get(elem), Type::Float(FloatKind::Float));
        return is_old.then(Vec::new);
    }
    let (kind, rest) = name.strip_prefix("experimental.vector.")?.split_once('.')?;
    Some(match kind {
        "extract" if !rest.starts_with("last.active.") => vec![ret, param(0)?],
        "insert" => vec![param(0)?, param(1)?],
        "partial" if rest.starts_with("reduce.add") => vec![param(0)?, param(1)?],
        "reverse" | "deinterleave2" => vec![param(0)?],
        "interleave2" => vec![ret],
        "reduce" => vec![param(usize::from(rest.starts_with("v2.")))?],
        _ => return None,
    })
}
