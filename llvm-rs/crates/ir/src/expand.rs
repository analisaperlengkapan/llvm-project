//! Constants from old bitcode that LLVM can no longer create, as the
//! instructions that `BitcodeReader::materializeValue` makes of them.

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::fold::NeedsInstructions;
use crate::function::{BlockId, FuncId};
use crate::inst::{
    AggregateIndices, FastMath, FcmpPred, IcmpPred, InsertValueData, InstId, InstKind,
};
use crate::module::{Module, binary_from_const, for_each_const_expr_operand_mut};
use crate::ty::Type;
use crate::value::{Operand, OperandKind};
use llvm_rust_support::{Error, FastHashMap, Result};

impl Module {
    /// The value to use in place of `operand` in `block`, with the
    /// instructions that compute it at the end of `pending`, or None when
    /// the operand stays.
    pub(crate) fn expand_operand(
        &mut self,
        fid: FuncId,
        block: BlockId,
        operand: Operand,
        pending: &mut Vec<InstId>,
    ) -> Result<Option<Operand>> {
        let OperandKind::Const(root) = operand.kind() else {
            return Ok(None);
        };
        match self.needs_instructions(root) {
            NeedsInstructions::No => return Ok(None),
            NeedsInstructions::Yes => {}
            NeedsInstructions::Invalid(problem) => return Err(Error::bitcode(problem)),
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
        Ok(made.get(&root).copied())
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
