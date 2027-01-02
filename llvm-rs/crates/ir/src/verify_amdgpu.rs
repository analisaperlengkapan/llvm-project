//! `llvm/lib/IR/VerifierAMDGPU.cpp`: the checks of AMDGPU allocas and of the
//! calls of AMDGPU intrinsics.

use crate::function::BlockId;
use crate::inst::{InstId, InstKind};
use crate::module::Module;
use crate::node_operands::{NodeOperands, as_string};
use crate::ty::Type;
use crate::value::{Operand, OperandKind};
use crate::verify::{Dump, VerifyError, push_dumps, without_dump};
use crate::verify_attrs::{AttrCheckCache, INREG};
use crate::verify_intrinsics::{Call, integer};
use llvm_rust_support::Error;

/// Where the names of the intrinsics below start.
pub(crate) const PREFIX: &str = "llvm.amdgcn.";

// `AMDGPUAS`.
const FLAT: u32 = 0;
const GLOBAL: u32 = 1;
const CONSTANT: u32 = 4;
const PRIVATE: u32 = 5;
const VGPR: u32 = 13;
const MAX_ADDRESS_SPACE: u32 = 15;

// `CallingConv::ID`.
const VS: u32 = 87;
const GS: u32 = 88;
const CS: u32 = 90;
const HS: u32 = 93;
const LS: u32 = 95;
const ES: u32 = 96;
const CS_CHAIN: u32 = 104;
const CS_CHAIN_PRESERVE: u32 = 105;
const GFX_WHOLE_WAVE: u32 = 124;

/// `Triple::isAMDGPU`: the arch is `amdgpu` or the legacy `amdgcn`.
pub(crate) fn target_is_amdgpu(module: &Module) -> bool {
    module.target_triple.as_deref().is_some_and(|triple| {
        triple
            .split('-')
            .next()
            .is_some_and(|arch| arch == "amdgcn" || arch.starts_with("amdgpu"))
    })
}

/// `verifyAMDGPUAlloca`: the messages for an alloca that is in `block`.
pub(crate) fn alloca_errors(
    module: &Module,
    kind: &InstKind,
    in_entry_block: bool,
) -> impl Iterator<Item = &'static str> {
    let mut messages = [None; 2];
    if let InstKind::Alloca {
        addrspace,
        count,
        inalloca,
        ..
    } = kind
    {
        // `AllocaInst::isStaticAlloca`.
        let is_static = in_entry_block
            && !inalloca
            && count.is_none_or(|count| integer(module, count).is_some());
        if !matches!(*addrspace, PRIVATE | VGPR) {
            messages[0] = Some("alloca on amdgpu must be in addrspace(5) or addrspace(13)");
        }
        if *addrspace == VGPR && !is_static {
            messages[1] = Some("dynamic alloca on amdgpu must be in addrspace(5)");
        }
    }
    messages.into_iter().flatten()
}

/// The operands of a matrix instruction whose elements are small
/// floating-point numbers packed in i32 vectors.
struct PackedMatrices {
    /// The two matrices, by argument number.
    sources: [usize; 2],
    /// The number of each one's element format.
    formats: [usize; 2],
    format_errors: [&'static str; 2],
    /// The sizes a matrix may have, and the size that the 8-bit, the 6-bit and
    /// the 4-bit formats need.
    sizes: [u32; 3],
}

const MFMA_SCALE: PackedMatrices = PackedMatrices {
    sources: [0, 1],
    formats: [3, 4],
    format_errors: [
        "invalid value for cbsz format",
        "invalid value for blgp format",
    ],
    sizes: [8, 6, 4],
};

const WMMA_SCALE: PackedMatrices = PackedMatrices {
    sources: [1, 3],
    formats: [0, 2],
    format_errors: ["invalid value for matrix format"; 2],
    sizes: [16, 12, 8],
};

impl Call<'_> {
    /// `verifyAMDGPUIntrinsicCall`.
    pub(crate) fn amdgpu(
        &self,
        name: &str,
        checked: &mut AttrCheckCache,
        errors: &mut Vec<VerifyError>,
    ) {
        let error = match name.strip_prefix(PREFIX).unwrap_or_default() {
            "kill" => self.callbr_kill(),
            "cs.chain" => self.cs_chain(checked, errors),
            "init.exec.from.input" => self.init_exec_from_input(checked),
            "set.inactive.chain.arg" => self.set_inactive_chain_arg(checked, errors),
            "call.whole.wave" => self.call_whole_wave(checked),
            "s.prefetch.data" => self.s_prefetch_data(),
            "load.to.lds"
            | "load.async.to.lds"
            | "global.load.lds"
            | "global.load.async.lds"
            | "raw.buffer.load.lds"
            | "raw.buffer.load.async.lds"
            | "raw.ptr.buffer.load.lds"
            | "raw.ptr.buffer.load.async.lds"
            | "struct.buffer.load.lds"
            | "struct.buffer.load.async.lds"
            | "struct.ptr.buffer.load.lds"
            | "struct.ptr.buffer.load.async.lds" => self.load_to_lds(),
            "mfma.scale.f32.16x16x128.f8f6f4" | "mfma.scale.f32.32x32x64.f8f6f4" => {
                self.scaled_matrices(&MFMA_SCALE)
            }
            "wmma.f32.16x16x128.f8f6f4"
            | "wmma.scale.f32.16x16x128.f8f6f4"
            | "wmma.scale16.f32.16x16x128.f8f6f4" => self.scaled_matrices(&WMMA_SCALE),
            name if name.starts_with("cooperative.atomic.") => self.cooperative_atomic(),
            name if name.starts_with("av.load.b") || name.starts_with("av.store.b") => self
                .last_string_error(
                    "the last argument to av load/store intrinsics must be a metadata string",
                ),
            _ => None,
        };
        errors.extend(error);
    }

    fn argument(&self, index: usize) -> Option<Operand> {
        self.data.args.get(index).copied()
    }

    /// Whether an argument is a parameter of the caller, and has `inreg`.
    fn parameter_in_register(&self, checked: &mut AttrCheckCache, index: usize) -> Option<bool> {
        let OperandKind::Local(local) = self.argument(index)?.kind() else {
            return None;
        };
        let function = self.function();
        function.local(local).is_param().then(|| {
            let attrs = function.param_attrs(local as usize);
            checked.facts(self.module, attrs).has(INREG)
        })
    }

    fn is_unreachable(&self, inst: InstId) -> bool {
        match &self.function().insts[inst].kind {
            InstKind::Unreachable => true,
            kind => self.calls_unreachable(kind),
        }
    }

    fn calls_unreachable(&self, kind: &InstKind) -> bool {
        matches!(kind, InstKind::Call { data, .. }
            if matches!(data.callee.kind(), OperandKind::Function(id)
                if self.module.name(self.module.functions[id].name)
                    == "llvm.amdgcn.unreachable"))
    }

    fn callbr_kill(&self) -> Option<VerifyError> {
        let function = self.function();
        let InstKind::CallBr { indirect_dests, .. } = &function.insts[self.inst_id].kind else {
            return None;
        };
        let &[dest] = &**indirect_dests else {
            return Some(without_dump(Error::verify(
                "callbr amdgcn_kill only supports one indirect dest",
            )));
        };
        let dest: BlockId = dest;
        let kind = |inst: &InstId| &function.insts[*inst].kind;
        let ends_there = match function.blocks.try_get(dest)?.insts.as_slice() {
            [.., before, last] => {
                matches!(kind(last), InstKind::Unreachable) || self.calls_unreachable(kind(before))
            }
            [last] => matches!(kind(last), InstKind::Unreachable),
            [] => return None,
        };
        (!ends_there).then(|| {
            without_dump(Error::verify(
                "callbr amdgcn_kill indirect dest needs to be unreachable",
            ))
        })
    }

    fn cs_chain(
        &self,
        checked: &mut AttrCheckCache,
        errors: &mut Vec<VerifyError>,
    ) -> Option<VerifyError> {
        if !matches!(
            self.function().calling_conv,
            CS | CS_CHAIN | CS_CHAIN_PRESERVE | ES | GS | HS | LS | VS
        ) {
            errors.push(self.call_error(
                "Intrinsic cannot be called from functions with this calling convention",
            ));
        }
        let message = if !checked.argument_has(self.module, self.data, 2, INREG) {
            "SGPR arguments must have the `inreg` attribute"
        } else if checked.argument_has(self.module, self.data, 3, INREG) {
            "VGPR arguments must not have the `inreg` attribute"
        } else if integer(self.module, self.argument(4)?)? >= 2 {
            "flags must be 0 or 1 for llvm.amdgcn.cs.chain"
        } else if !self.next.is_some_and(|next| self.is_unreachable(next)) {
            "llvm.amdgcn.cs.chain must be followed by unreachable"
        } else {
            return None;
        };
        Some(self.call_error(message))
    }

    fn init_exec_from_input(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        (self.parameter_in_register(checked, 0) != Some(true)).then(|| {
            self.call_error(
                "only inreg arguments to the parent function are valid as inputs to this intrinsic",
            )
        })
    }

    fn set_inactive_chain_arg(
        &self,
        checked: &mut AttrCheckCache,
        errors: &mut Vec<VerifyError>,
    ) -> Option<VerifyError> {
        if !matches!(self.function().calling_conv, CS_CHAIN | CS_CHAIN_PRESERVE) {
            errors.push(self.call_error(
                "Intrinsic can only be used from functions with the amdgpu_cs_chain or \
                 amdgpu_cs_chain_preserve calling conventions",
            ));
        }
        let message = if checked.argument_has(self.module, self.data, 1, INREG) {
            "Value for inactive lanes must not have the `inreg` attribute"
        } else {
            match self.parameter_in_register(checked, 1) {
                None => "Value for inactive lanes must be a function argument",
                Some(true) => "Value for inactive lanes must be a VGPR function argument",
                Some(false) => return None,
            }
        };
        Some(self.call_error(message))
    }

    fn call_whole_wave(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        let module = self.module;
        let OperandKind::Function(callee) = self.argument(0)?.kind() else {
            return Some(self.call_error("Indirect whole wave calls are not allowed"));
        };
        let callee = module.functions.try_get(callee)?;
        let Type::Function {
            params, varargs, ..
        } = module.types.get(callee.ty)
        else {
            return None;
        };
        let args = &self.data.args;
        let message = if callee.calling_conv != GFX_WHOLE_WAVE {
            "Callee must have the amdgpu_gfx_whole_wave calling convention"
        } else if *varargs {
            "Variadic whole wave calls are not allowed"
        } else if args.len() != params.len() {
            "Call argument count must match callee argument count"
        } else if !matches!(module.types.get(*params.first()?), Type::Int(1)) {
            "Callee must have i1 as its first argument"
        } else {
            params.iter().enumerate().skip(1).find_map(|(index, ty)| {
                if args[index].ty != *ty {
                    return Some("Argument types must match");
                }
                let on_call = checked.argument_has(module, self.data, index, INREG);
                let on_callee = checked.facts(module, callee.param_attrs(index)).has(INREG);
                (on_call != on_callee).then_some("Argument inreg attributes must match")
            })?
        };
        Some(self.call_error(message))
    }

    fn address_space(&self, index: usize) -> Option<u32> {
        match self.module.types.get(self.argument(index)?.ty) {
            Type::Pointer(space) => Some(*space),
            _ => None,
        }
    }

    fn s_prefetch_data(&self) -> Option<VerifyError> {
        // `AMDGPU::isFlatGlobalAddrSpace`.
        let space = self.address_space(0)?;
        let is_global = matches!(space, FLAT | GLOBAL | CONSTANT) || space > MAX_ADDRESS_SPACE;
        (!is_global).then(|| {
            without_dump(Error::verify(
                "llvm.amdgcn.s.prefetch.data only supports global or constant memory",
            ))
        })
    }

    fn load_to_lds(&self) -> Option<VerifyError> {
        let size = integer(self.module, self.argument(2)?)?;
        (!matches!(size, 1 | 2 | 4 | 12 | 16)).then(|| {
            self.call_error(
                "invalid data size for load-to-LDS intrinsic; must be 1, 2, 4, 12, or 16",
            )
        })
    }

    fn cooperative_atomic(&self) -> Option<VerifyError> {
        if !matches!(self.address_space(0)?, FLAT | GLOBAL) {
            let message = "cooperative atomic intrinsics require a generic or global pointer";
            let mut error = self.call_error(message);
            push_dumps(&mut error, &[self.argument_dump(0)]);
            return Some(error);
        }
        self.last_string_error(
            "cooperative atomic intrinsics require that the last argument is a metadata string",
        )
    }

    /// The error for a last argument that is no node with one string.
    fn last_string_error(&self, message: &str) -> Option<VerifyError> {
        let last = self.data.args.len().checked_sub(1)?;
        let is_string = match self.data.args[last].kind() {
            OperandKind::Metadata(id) => NodeOperands::of(self.module, id).is_some_and(|node| {
                node.len() == 1 && as_string(self.module, node.get(0)).is_some()
            }),
            _ => false,
        };
        (!is_string).then(|| {
            let mut error = self.call_error(message);
            push_dumps(&mut error, &[self.argument_dump(last)]);
            error
        })
    }

    fn scaled_matrices(&self, matrices: &PackedMatrices) -> Option<VerifyError> {
        // C++ prints the call first, and then the arguments.
        let error = |message: &str, arguments: &[usize]| {
            let mut error = self.call_error(message);
            let dumps: Vec<Dump> = arguments
                .iter()
                .map(|index| self.argument_dump(*index))
                .collect();
            push_dumps(&mut error, &dumps);
            Some(error)
        };
        let mut needed = [0; 2];
        for (at, &index) in matrices.formats.iter().enumerate() {
            needed[at] = match integer(self.module, self.argument(index)?)? {
                0 | 1 => matrices.sizes[0],
                2 | 3 => matrices.sizes[1],
                4 => matrices.sizes[2],
                _ => return error(matrices.format_errors[at], &[index]),
            };
        }
        let mut lengths = [0; 2];
        for (at, &index) in matrices.sources.iter().enumerate() {
            lengths[at] = match self.arg_type(index)? {
                Type::Vector {
                    elem,
                    len,
                    scalable: false,
                } if matches!(self.module.types.get(*elem), Type::Int(32))
                    && matrices.sizes.contains(len) =>
                {
                    *len
                }
                _ => {
                    let [large, middle, small] = matrices.sizes;
                    return error(
                        &format!(
                            "operand {index} must be {small}, {middle} or {large} element i32 \
                             vector"
                        ),
                        &[index],
                    );
                }
            };
        }
        let at = (0..2).find(|&at| lengths[at] < needed[at])?;
        error(
            "invalid vector type for format",
            &[matrices.sources[at], matrices.formats[at]],
        )
    }
}
