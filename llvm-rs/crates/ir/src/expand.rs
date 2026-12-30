//! Constants from old bitcode that LLVM can no longer create, as the
//! instructions that `BitcodeReader::materializeValue` makes of them.

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::debug::DebugRecord;
use crate::fold::{CYCLIC, NeedsInstructions};
use crate::function::{BlockId, FuncId};
use crate::inst::{
    AggregateIndices, AtomicOrdering, FastMath, FcmpPred, IcmpPred, InsertValueData, InstId,
    InstKind,
};
use crate::module::{
    Metadata, Module, binary_from_const, for_each_const_expr_operand_mut, for_each_operand_mut,
};
use crate::ty::Type;
use crate::value::{Operand, OperandKind};
use llvm_rust_support::{Error, FastHashMap, Result};

impl Module {
    /// Expands the operands of one instruction but a phi, in the order in
    /// which C++ reads them.
    pub(crate) fn expand_inst_operands(
        &mut self,
        fid: FuncId,
        block: BlockId,
        kind: &mut InstKind,
        pending: &mut Vec<InstId>,
    ) -> Result<()> {
        let record = record_error(kind);
        // C++ has no place for instructions when it reads these.
        let is_pad = matches!(
            kind,
            InstKind::LandingPad { .. } | InstKind::CatchPad { .. } | InstKind::CleanupPad { .. }
        );
        let mut result = Ok(());
        let mut expand = |operand: &mut Operand, record| {
            if result.is_err() || !self.operand_needs_instructions(*operand) {
                return;
            }
            if is_pad {
                result = Err(Error::bitcode(record));
                return;
            }
            match self.expand_operand(fid, block, *operand, record, pending) {
                Ok(value) => *operand = value,
                Err(problem) => result = Err(problem),
            }
        };
        // Those that C++ does not read in the order of the visitor below.
        match kind {
            InstKind::Store { ptr, .. } => expand(ptr, record),
            InstKind::Select {
                on_true, on_false, ..
            } => {
                expand(on_true, record);
                expand(on_false, record);
            }
            InstKind::InsertElement { vector, value, .. } => {
                expand(vector, "Invalid insertelement record");
                expand(value, "Invalid insertelement record");
            }
            InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. } => {
                // Each bundle has a record before that of the call.
                for bundle in &mut data.operand_bundles {
                    for input in &mut bundle.inputs {
                        expand(input, "Invalid operand bundle record");
                    }
                }
            }
            _ => {}
        }
        for_each_operand_mut(kind, |operand| expand(operand, record));
        result?;
        if let InstKind::Switch { cases, .. } = kind
            && cases
                .iter()
                .any(|(value, _)| self.needs_instructions(*value) != NeedsInstructions::No)
        {
            return Err(Error::bitcode(record));
        }
        Ok(())
    }

    /// Expands the values in the debug records of `inst`. `block` is the one
    /// that C++ reads when it comes to them, if any is left.
    pub(crate) fn expand_debug_records(
        &mut self,
        fid: FuncId,
        block: Option<BlockId>,
        inst: InstId,
        pending: &mut Vec<InstId>,
    ) -> Result<()> {
        let value_of = |module: &Self, record: &DebugRecord| match module.metadata(record.location?)
        {
            Metadata::Value { ty, value } => {
                let operand = Operand::constant(*ty, *value);
                module
                    .operand_needs_instructions(operand)
                    .then_some(operand)
            }
            _ => None,
        };
        let records = self.functions[fid].inst_metadata.debug_records(inst);
        if !records
            .iter()
            .any(|record| value_of(self, record).is_some())
        {
            return Ok(());
        }
        let records = records.to_vec();
        // A record belongs to the instruction that was the last one when it
        // was read, which is a new one after a value that needed any.
        let mut owner = inst;
        let mut owned = Vec::new();
        for mut record in records {
            let Some(operand) = value_of(self, &record) else {
                owned.push(record);
                continue;
            };
            let error = "Invalid dbg record: invalid value";
            let block = block.ok_or_else(|| Error::bitcode(error))?;
            let length = self.functions[fid].blocks[block].insts.len();
            let value = self.expand_operand(fid, block, operand, error, pending)?;
            // The caller puts those in `pending` at the start of the block.
            self.functions[fid].blocks[block].insts.truncate(length);
            if let OperandKind::Local(local) = value.kind() {
                record.location = Some(self.add_metadata(Metadata::LocalValue {
                    function: fid,
                    ty: value.ty,
                    local,
                }));
            }
            owned.push(record);
            if let Some(&last) = pending.last() {
                let metadata = &mut self.functions[fid].inst_metadata;
                metadata.set_debug_records(owner, std::mem::take(&mut owned));
                owner = last;
            }
        }
        let metadata = &mut self.functions[fid].inst_metadata;
        metadata.set_debug_records(owner, owned);
        Ok(())
    }

    /// The value to use in place of `operand` in `block`, with the
    /// instructions that compute it at the end of `pending`. `record` is the
    /// error for a constant that nothing can use.
    pub(crate) fn expand_operand(
        &mut self,
        fid: FuncId,
        block: BlockId,
        operand: Operand,
        record: &'static str,
        pending: &mut Vec<InstId>,
    ) -> Result<Operand> {
        let OperandKind::Const(root) = operand.kind() else {
            return Ok(operand);
        };
        match self.needs_instructions(root) {
            NeedsInstructions::No => return Ok(operand),
            NeedsInstructions::Yes => {}
            // Divergence D-0055: C++ runs out of memory.
            NeedsInstructions::Invalid(CYCLIC) => return Err(Error::bitcode(CYCLIC)),
            NeedsInstructions::Invalid(_) => return Err(Error::bitcode(record)),
        }
        // Each constant once for each operand, after its own operands.
        let mut made: FastHashMap<ConstId, Operand> = FastHashMap::default();
        let mut stack = vec![root];
        while let Some(&id) = stack.last() {
            if made.contains_key(&id) {
                stack.pop();
                continue;
            }
            let first = stack.len();
            self.for_each_operand_of_const(id, |operand| {
                if self.needs_instructions(operand) != NeedsInstructions::No
                    && !made.contains_key(&operand)
                {
                    stack.push(operand);
                }
            });
            if stack.len() > first {
                // The first operand comes first.
                stack[first..].reverse();
                continue;
            }
            stack.pop();
            let value = self.emit_const(fid, block, id, &made, pending)?;
            made.insert(id, value);
        }
        Ok(made.get(&root).copied().unwrap_or(operand))
    }

    /// The instructions for one constant whose operands are in `made` if they
    /// need instructions, too.
    fn emit_const(
        &mut self,
        fid: FuncId,
        block: BlockId,
        id: ConstId,
        made: &FastHashMap<ConstId, Operand>,
        pending: &mut Vec<InstId>,
    ) -> Result<Operand> {
        let ty = self.constant(id).ty;
        let mut expr = match &self.constant(id).kind {
            ConstKind::Aggregate(elements) => {
                let elements = elements.clone();
                let vector = matches!(self.types.get(ty), Type::Vector { .. });
                // C++ makes fewer instructions for missing elements, and
                // `insertelement` may have any index. It stops at an
                // assertion for the rest.
                let fits = elements.iter().enumerate().all(|(index, element)| {
                    let expected = match self.types.get(ty) {
                        Type::Struct { fields, .. } => fields.get(index).copied(),
                        Type::Array { elem, len } => ((index as u64) < *len).then_some(*elem),
                        _ => self.types.vector_element(ty),
                    };
                    expected == Some(self.constant(*element).ty)
                });
                if !fits {
                    return Err(Error::bitcode("Incorrect element in an aggregate constant"));
                }
                let i32_ty = self.types.int(32);
                let mut aggregate = Operand::constant(ty, self.const_poison(ty));
                for (index, element) in elements.into_iter().enumerate() {
                    let value = Operand::constant(self.constant(element).ty, element);
                    let value = made.get(&element).copied().unwrap_or(value);
                    let kind = if vector {
                        let index = self.const_int(i32_ty, index as u128);
                        InstKind::InsertElement {
                            vector: aggregate,
                            value,
                            index: Operand::constant(i32_ty, index),
                        }
                    } else {
                        InstKind::InsertValue {
                            data: Box::new(InsertValueData {
                                aggregate,
                                value,
                                indices: AggregateIndices::from_iter([index as u32]),
                            }),
                        }
                    };
                    let name = "constexpr.ins";
                    aggregate = self.emit_const_expr_inst(fid, block, name, kind, ty, pending);
                }
                return Ok(aggregate);
            }
            ConstKind::Expr(expr) => expr.clone(),
            _ => unreachable!("only aggregates and expressions need instructions"),
        };
        for_each_const_expr_operand_mut(&mut expr, |operand| {
            if let OperandKind::Const(id) = operand.kind()
                && let Some(value) = made.get(&id)
            {
                *operand = *value;
            }
        });
        let kind = match expr {
            ConstExpr::Cmp {
                pred,
                is_float: true,
                lhs,
                rhs,
            } => InstKind::FCmp {
                pred: FcmpPred::from_code(u64::from(pred))
                    .ok_or_else(|| Error::bitcode("invalid predicate of a constant fcmp"))?,
                flags: FastMath::default(),
                lhs,
                rhs,
            },
            ConstExpr::Cmp { pred, lhs, rhs, .. } => InstKind::ICmp {
                pred: IcmpPred::from_code(u64::from(pred))
                    .ok_or_else(|| Error::bitcode("invalid predicate of a constant icmp"))?,
                samesign: false,
                lhs,
                rhs,
            },
            ConstExpr::Select {
                cond,
                true_value: on_true,
                false_value: on_false,
            } => InstKind::Select {
                cond,
                on_true,
                on_false,
                fastmath: FastMath::default(),
            },
            ConstExpr::Unary { value, .. } => InstKind::FNeg {
                flags: FastMath::default(),
                value,
            },
            ConstExpr::Binary {
                op,
                lhs,
                rhs,
                flags,
            } => binary_from_const(op, lhs, rhs, flags),
            ConstExpr::Cast { op, value } => InstKind::Cast {
                op,
                value,
                to: ty,
                flags: 0,
            },
            ConstExpr::Gep(gep) => InstKind::Gep {
                flags: gep.flags as u8,
                source_ty: gep.source_ty,
                ptr: gep.ptr,
                indices: gep.indices.into_boxed_slice(),
            },
            ConstExpr::ExtractElement { vector, index } => {
                InstKind::ExtractElement { vector, index }
            }
            ConstExpr::InsertElement {
                vector,
                value,
                index,
            } => InstKind::InsertElement {
                vector,
                value,
                index,
            },
            ConstExpr::ShuffleVector { lhs, rhs, mask } => InstKind::ShuffleVector {
                first: lhs,
                second: rhs,
                mask,
            },
            // C++ has no instruction for these, and stops at an assertion.
            ConstExpr::Ptrauth { .. }
            | ConstExpr::DsoLocalEquivalent { .. }
            | ConstExpr::NoCfi { .. } => {
                return Err(Error::bitcode(
                    "a constant expression has an operand that is an instruction now",
                ));
            }
        };
        Ok(self.emit_const_expr_inst(fid, block, "constexpr", kind, ty, pending))
    }
}

/// The error of `BitcodeReader::parseFunctionBody` for an operand that it
/// cannot read, in the record that the current bitcode writer makes for this
/// instruction.
fn record_error(kind: &InstKind) -> &'static str {
    match kind {
        InstKind::Binary { .. } => "Invalid binary operator record",
        InstKind::FNeg { .. } => "Invalid unary operator record",
        InstKind::Cast { .. } => "Invalid cast record",
        InstKind::ICmp { .. } | InstKind::FCmp { .. } => "Invalid comparison record",
        InstKind::Alloca { .. } => "Invalid alloca record",
        InstKind::Load { ordering, .. } if *ordering != AtomicOrdering::NotAtomic => {
            "Invalid load atomic record"
        }
        InstKind::Load { .. } => "Invalid load record",
        InstKind::Store { ordering, .. } if *ordering != AtomicOrdering::NotAtomic => {
            "Invalid store atomic record"
        }
        InstKind::Store { .. } => "Invalid store record",
        InstKind::AtomicRmw { .. } => "Invalid atomicrmw record",
        InstKind::CmpXchg { .. } => "Invalid cmpxchg record",
        InstKind::Fence { .. } => "Invalid fence record",
        InstKind::Gep { .. } => "Invalid gep record",
        InstKind::Call { .. } => "Invalid call record",
        InstKind::Invoke { .. } => "Invalid invoke record",
        InstKind::CallBr { .. } => "Invalid callbr record",
        InstKind::LandingPad { .. } => "Invalid landingpad record",
        InstKind::Resume { .. } => "Invalid resume record",
        InstKind::CatchSwitch { .. } => "Invalid catchswitch record",
        InstKind::CatchPad { .. } | InstKind::CleanupPad { .. } => {
            "Invalid catchpad/cleanuppad record"
        }
        InstKind::CatchRet { .. } => "Invalid catchret record",
        InstKind::CleanupRet { .. } => "Invalid cleanupret record",
        InstKind::Phi { .. } => "Invalid phi record",
        InstKind::Select { .. } => "Invalid vector select record",
        InstKind::Ret { .. } => "Invalid ret record",
        InstKind::Br { .. } | InstKind::CondBr { .. } => "Invalid br record",
        InstKind::Switch { .. } => "Invalid switch record",
        InstKind::IndirectBr { .. } => "Invalid indirectbr record",
        InstKind::ExtractValue { .. } => "Invalid extractvalue record",
        InstKind::InsertValue { .. } => "Invalid insertvalue record",
        InstKind::ExtractElement { .. } => "Invalid extractelement record",
        // The first two operands have "Invalid insertelement record".
        InstKind::InsertElement { .. } => "Invalid insert element record",
        InstKind::ShuffleVector { .. } => "Invalid shufflevector record",
        InstKind::Freeze { .. } => "Invalid freeze record",
        InstKind::VaArg { .. } => "Invalid va_arg record",
        InstKind::Unreachable => "Invalid record",
    }
}
