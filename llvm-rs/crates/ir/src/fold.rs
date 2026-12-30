//! The folds that LLVM applies whenever it creates a constant expression
//! (`llvm/lib/IR/ConstantFold.cpp`), for the operations that are still
//! constant expressions: `add`, `sub`, `xor`, the casts without a change of
//! value, `getelementptr` and the three vector operations.
//!
//! Every operand is folded before its user, so each fold looks at a fixed
//! number of levels of its operands and never walks an expression to its
//! leaves. A fold over the lanes of a vector takes its lanes from a budget
//! that the whole module shares.

use crate::constant::{ConstExpr, ConstId, ConstKind, Constant, GepExpr};
use crate::inst::{BinOp, CastOp};
use crate::module::{
    Module, ScalableTypes, for_each_const_expr_operand, for_each_const_expr_operand_mut, int_mask,
    is_supported_cast_op, operand_const_id, removed_const_expr,
};
use crate::ty::{FloatKind, Type, TypeId};
use crate::value::Operand;

/// How many lanes the folds of one module may make beyond [`FREE_LANES`] for
/// each: 512 MiB with the keys that find an equal vector, as much as LLVM's
/// data vectors of `i64` need. Bitcode can apply n operations to one vector
/// of n lanes, or splat one lane to 2^32 of them. A vector expression over
/// the budget stays as it is: divergence D-0054
/// (docs/rust-native/divergences.md).
pub(crate) const FOLDED_LANES: u64 = 1 << 26;

/// Vectors with no more lanes than this do not use the budget: what they
/// take grows with the number of operations in the input.
const FREE_LANES: u32 = 256;

/// The answer of a walk over more lanes or `insertelement`s than this is
/// remembered, for up to [`FOUND_LANES`] of the latter in all.
const SHORT_WALK: usize = 8;
const FOUND_LANES: usize = 1 << 20;

/// What the folds of one module remember.
#[derive(Clone, Debug)]
pub(crate) struct FoldState {
    /// Lanes that are left of [`FOLDED_LANES`].
    pub(crate) lanes_left: u64,
    /// The vectors that lane-wise casts made. Casts back and forth between
    /// two types meet the same two vectors again: without this, n casts of
    /// n lanes cost n * n.
    casts: llvm_rust_support::FastHashMap<(CastOp, ConstId, TypeId), ConstId>,
    /// The scalar `getelementptr` of one lane of a vector one, by the vector
    /// expression and the index. A chain of them shares its levels.
    gep_lanes: llvm_rust_support::FastHashMap<(ConstId, ConstId), ConstId>,
    /// The splats of [`Module::const_splat`]. Text names the same one again
    /// and again, and only the first has new lanes.
    splats: llvm_rust_support::FastHashMap<(TypeId, ConstId), ConstId>,
    /// The one value in every lane, or None, of vectors that are not short:
    /// many operations can ask for it.
    splat_values: llvm_rust_support::FastHashMap<ConstId, Option<ConstId>>,
    /// Where a lane of an `insertelement` below others was found. Without
    /// this, n extracts from n of them cost n * n.
    found_lanes: llvm_rust_support::FastHashMap<(ConstId, u128), Lane>,
    /// Constants from bitcode that hold an operation which is no constant
    /// expression in LLVM any more, with the name of the first one. They
    /// become instructions, which are not folded.
    removed: llvm_rust_support::FastHashMap<ConstId, &'static str>,
    /// Constants from bitcode that nothing can use, and why.
    invalid: llvm_rust_support::FastHashMap<ConstId, &'static str>,
    scalable_types: ScalableTypes,
}

/// Slots of [`Module::fold_constant_slots`], and the vectors they stand for.
pub type LongVectors = llvm_rust_support::FastHashMap<ConstId, ConstId>;

/// Why a constant that refers to itself through its operands is invalid.
/// LLVM does not end when something uses it.
pub(crate) const CYCLIC: &str = "cyclic constant reference";

impl Default for FoldState {
    fn default() -> Self {
        Self {
            lanes_left: FOLDED_LANES,
            casts: Default::default(),
            gep_lanes: Default::default(),
            splats: Default::default(),
            splat_values: Default::default(),
            found_lanes: Default::default(),
            removed: Default::default(),
            invalid: Default::default(),
            scalable_types: Default::default(),
        }
    }
}

/// Whether an instruction can use a constant from bitcode as it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeedsInstructions {
    No,
    Yes,
    /// Nothing can use it, and why.
    Invalid(&'static str),
}

/// The scalar class of a type that a bitcast can convert.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BitcastScalar {
    Int(u32),
    Byte(u32),
    Float(FloatKind),
    Pointer,
    Other,
}

/// Where one lane of a vector constant comes from.
#[derive(Clone, Copy, Debug)]
enum Lane {
    Known(ConstId),
    /// The same lane of each vector operand of this `getelementptr`.
    Gep(ConstId),
    /// Only an `extractelement` from this vector names it.
    Unknown(ConstId),
}

impl Module {
    /// The constant that `expr` of type `ty` folds to when it is created, or
    /// None when it stays an expression with its own flags.
    pub(crate) fn fold_const_expr(&mut self, ty: TypeId, expr: &ConstExpr) -> Option<ConstId> {
        match expr {
            ConstExpr::Binary { op, lhs, rhs, .. } => {
                self.fold_binary(ty, *op, operand_const_id(*lhs)?, operand_const_id(*rhs)?, 2)
            }
            ConstExpr::Cast { op, value } => self.fold_cast(ty, *op, operand_const_id(*value)?),
            ConstExpr::Gep(gep) => self.fold_gep(ty, gep),
            ConstExpr::InsertElement {
                vector,
                value,
                index,
            } => self.fold_insert_element(
                ty,
                operand_const_id(*vector)?,
                operand_const_id(*value)?,
                operand_const_id(*index)?,
            ),
            ConstExpr::ExtractElement { vector, index } => {
                self.fold_extract_element(operand_const_id(*vector)?, operand_const_id(*index)?)
            }
            ConstExpr::ShuffleVector { lhs, rhs, mask } => self.fold_shuffle_vector(
                ty,
                operand_const_id(*lhs)?,
                operand_const_id(*rhs)?,
                operand_const_id(*mask)?,
            ),
            _ => None,
        }
    }

    /// Folds the constants in `slots`, which bitcode records filled while
    /// their operands could still be unknown: each after its operands, as
    /// `BitcodeReader::materializeValue` creates them. `folded` gets each
    /// slot with an expression that folded and the constant it equals now.
    ///
    /// The answer has the slots whose constant is a long vector. Only the
    /// constant has its lanes, and is what the slot stands for: a copy for
    /// each of n operations on n lanes would cost n * n.
    pub fn fold_constant_slots(
        &mut self,
        slots: std::ops::Range<u32>,
        mut folded: impl FnMut(ConstId, ConstId),
    ) -> LongVectors {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum State {
            New,
            Open,
            Done,
        }
        let mut states = vec![State::New; slots.len()];
        let mut stack = Vec::new();
        let mut long = LongVectors::default();
        for root in slots.clone() {
            let id = ConstId::from_raw(root);
            // Most constants have no operands: nothing folds or is wrong.
            if !matches!(
                self.constant(id).kind,
                ConstKind::Aggregate(_) | ConstKind::Expr(_)
            ) {
                states[(root - slots.start) as usize] = State::Done;
                continue;
            }
            stack.push(id);
            while let Some(&id) = stack.last() {
                let slot = (id.raw() - slots.start) as usize;
                match states[slot] {
                    State::New => {
                        states[slot] = State::Open;
                        let mut cyclic = false;
                        let mut visit = |id: ConstId| {
                            if slots.contains(&id.raw()) {
                                match states[(id.raw() - slots.start) as usize] {
                                    State::New => stack.push(id),
                                    State::Open => cyclic = true,
                                    State::Done => {}
                                }
                            }
                        };
                        match &self.constant(id).kind {
                            ConstKind::Aggregate(elements) => {
                                elements.iter().for_each(|element| visit(*element));
                            }
                            ConstKind::Expr(expr) => for_each_const_expr_operand(expr, |operand| {
                                operand_const_id(*operand).into_iter().for_each(&mut visit);
                            }),
                            _ => {}
                        }
                        if cyclic {
                            self.folds.invalid.insert(id, CYCLIC);
                        }
                    }
                    State::Open => {
                        stack.pop();
                        states[slot] = State::Done;
                        self.fold_constant_slot(id, &mut long, &mut folded);
                    }
                    State::Done => {
                        stack.pop();
                    }
                }
            }
        }
        long
    }

    fn fold_constant_slot(
        &mut self,
        id: ConstId,
        long: &mut LongVectors,
        folded: &mut impl FnMut(ConstId, ConstId),
    ) {
        if !long.is_empty() {
            match &mut self.constants[id].kind {
                ConstKind::Aggregate(elements) => {
                    for element in elements {
                        *element = *long.get(element).unwrap_or(element);
                    }
                }
                ConstKind::Expr(expr) => for_each_const_expr_operand_mut(expr, |operand| {
                    if let Some(vector) = operand_const_id(*operand).and_then(|id| long.get(&id)) {
                        *operand = Operand::constant(operand.ty, *vector);
                    }
                }),
                _ => {}
            }
        }
        let (mut problem, removed) = self.operand_problems(id);
        if let Some(operation) = removed {
            self.folds.removed.insert(id, operation);
        }
        if problem.is_none() {
            if let Some(operation) = self.removed_operation(id) {
                self.folds.removed.insert(id, operation);
                return;
            }
            problem = self.invalid_elements(id);
        }
        if let Some(problem) = problem {
            // Nothing may walk the operands of one that holds itself.
            self.constants[id].kind = ConstKind::Poison;
            self.folds.invalid.insert(id, problem);
            return;
        }
        let ty = self.constant(id).ty;
        match &self.constant(id).kind {
            ConstKind::Aggregate(elements) => {
                if let Some(kind) = self.uniform_aggregate(ty, elements) {
                    self.constants[id].kind = kind;
                }
            }
            ConstKind::Expr(_) => {
                // The expression stays in its slot: nothing refers to it
                // while it folds.
                let ConstKind::Expr(expr) =
                    std::mem::replace(&mut self.constants[id].kind, ConstKind::Poison)
                else {
                    return;
                };
                let expr = self.upgrade_bitcast(ty, expr);
                self.constants[id].kind = match self.fold_const_expr(ty, &expr) {
                    Some(source) => {
                        folded(id, source);
                        match &self.constant(source).kind {
                            ConstKind::Aggregate(lanes) if lanes.len() > FREE_LANES as usize => {
                                long.insert(id, source);
                                ConstKind::Expr(expr)
                            }
                            kind => kind.clone(),
                        }
                    }
                    None => ConstKind::Expr(match expr {
                        ConstExpr::Gep(mut gep) => {
                            self.normalize_gep_indices(gep.source_ty, ty, &mut gep.indices);
                            ConstExpr::Gep(gep)
                        }
                        expr => expr,
                    }),
                };
            }
            _ => {}
        }
    }

    /// Why nothing can use this constant from bitcode, if it holds itself or
    /// an operand is invalid, and the removed operation in an operand before
    /// that one. The operands are folded.
    fn operand_problems(&self, id: ConstId) -> (Option<&'static str>, Option<&'static str>) {
        let FoldState {
            invalid, removed, ..
        } = &self.folds;
        if invalid.is_empty() && removed.is_empty() {
            return (None, None);
        }
        let mut problem = invalid.get(&id).copied();
        let mut operation = None;
        self.for_each_operand_of_const(id, |operand| {
            if problem.is_none() && operation.is_none() {
                operation = removed.get(&operand).copied();
            }
            problem = problem.or_else(|| invalid.get(&operand).copied());
        });
        (problem, operation)
    }

    /// Why C++ cannot create an aggregate, or a reference to a global value,
    /// from the operands that bitcode has for it, if so.
    fn invalid_elements(&self, id: ConstId) -> Option<&'static str> {
        let constant = self.constant(id);
        let kind_of = |operand: &Operand| {
            operand_const_id(*operand).map(|operand| &self.constant(operand).kind)
        };
        let is_global = |operand: &Operand| {
            matches!(
                kind_of(operand),
                Some(ConstKind::Global(_) | ConstKind::Function(_))
            )
        };
        let elements = match &constant.kind {
            ConstKind::Aggregate(elements) => elements,
            ConstKind::Expr(ConstExpr::DsoLocalEquivalent { value }) => {
                return (!is_global(value)).then_some("dso_local operand must be GlobalValue");
            }
            ConstKind::Expr(ConstExpr::NoCfi { value }) => {
                return (!is_global(value)).then_some("no_cfi operand must be GlobalValue");
            }
            ConstKind::Expr(ConstExpr::Ptrauth { operands }) => {
                let is_int = |at: usize| {
                    let kind = operands.get(at).and_then(kind_of);
                    matches!(kind, Some(ConstKind::Int(_)))
                };
                return if !is_int(1) {
                    Some("ptrauth key operand must be ConstantInt")
                } else if !is_int(2) {
                    Some("ptrauth disc operand must be ConstantInt")
                } else if operands
                    .get(4)
                    .is_some_and(|symbol| !matches!(self.types.get(symbol.ty), Type::Pointer(_)))
                {
                    Some("ptrauth deactivation symbol operand must be a pointer")
                } else {
                    None
                };
            }
            _ => return None,
        };
        let has_type = |id: &ConstId, ty: TypeId| self.constant(*id).ty == ty;
        let (count, types_fit, wrong_count, wrong_type) = match self.types.get(constant.ty) {
            Type::Struct { fields, .. } => (
                fields.len() as u64,
                elements
                    .iter()
                    .zip(fields)
                    .all(|(id, ty)| has_type(id, *ty)),
                "Invalid number of elements in struct initializer",
                "Incorrect type in struct initializer",
            ),
            Type::Array { elem, len } => (
                *len,
                elements.iter().all(|id| has_type(id, *elem)),
                "Invalid number of elements in array initializer",
                "Incorrect type in array initializer",
            ),
            Type::Vector { elem, len, .. } => (
                u64::from(*len),
                elements.iter().all(|id| has_type(id, *elem)),
                "Invalid number of elements in vector initializer",
                "Incorrect type in vector initializer",
            ),
            _ => return None,
        };
        if elements.len() as u64 != count {
            Some(wrong_count)
        } else if !types_fit {
            Some(wrong_type)
        } else {
            None
        }
    }

    /// The first operation in this constant that is no constant expression
    /// any more, in the order in which LLVM creates them. The operands are
    /// folded.
    fn removed_operation(&mut self, id: ConstId) -> Option<&'static str> {
        let removed = &self.folds.removed;
        if !removed.is_empty() {
            let mut found = None;
            self.for_each_operand_of_const(id, |operand| {
                found = found.or_else(|| removed.get(&operand).copied());
            });
            if found.is_some() {
                return found;
            }
        }
        match &self.constants[id].kind {
            // `isSupportedGetElementPtr`.
            ConstKind::Expr(ConstExpr::Gep(gep)) => {
                let scalable = &mut self.folds.scalable_types;
                let scalable = scalable.contains(&self.types, gep.source_ty);
                scalable.then_some("getelementptr")
            }
            ConstKind::Expr(expr) => removed_const_expr(expr),
            _ => None,
        }
    }

    pub(crate) fn for_each_operand_of_const(&self, id: ConstId, mut visit: impl FnMut(ConstId)) {
        match &self.constant(id).kind {
            ConstKind::Aggregate(elements) => elements.iter().copied().for_each(visit),
            ConstKind::Expr(expr) => for_each_const_expr_operand(expr, |operand| {
                operand_const_id(*operand).into_iter().for_each(&mut visit);
            }),
            _ => {}
        }
    }

    /// Whether an instruction could use a constant that has to become
    /// instructions, or an invalid one. Constants that an upgrade made after
    /// the blocks of constants were read are looked at here: each has its
    /// operands before it.
    pub(crate) fn find_removed_const_exprs(&mut self) -> bool {
        let mut scalable = std::mem::take(&mut self.folds.scalable_types);
        let any = self
            .constants
            .iter()
            .any(|(_, constant)| match &constant.kind {
                ConstKind::Expr(ConstExpr::Gep(gep)) => {
                    scalable.contains(&self.types, gep.source_ty)
                }
                ConstKind::Expr(expr) => removed_const_expr(expr).is_some(),
                _ => false,
            });
        self.folds.scalable_types = scalable;
        if any {
            let ids: Vec<ConstId> = self.constants.iter().map(|(id, _)| id).collect();
            for id in ids {
                if !self.folds.removed.contains_key(&id)
                    && let Some(operation) = self.removed_operation(id)
                {
                    self.folds.removed.insert(id, operation);
                }
            }
        }
        any || !self.folds.invalid.is_empty()
    }

    #[inline]
    pub(crate) fn needs_instructions(&self, id: ConstId) -> NeedsInstructions {
        if !self.has_unusable_constants() {
            NeedsInstructions::No
        } else if let Some(problem) = self.folds.invalid.get(&id) {
            NeedsInstructions::Invalid(problem)
        } else if self.folds.removed.contains_key(&id) {
            NeedsInstructions::Yes
        } else {
            NeedsInstructions::No
        }
    }

    pub(crate) fn operand_needs_instructions(&self, operand: Operand) -> bool {
        operand_const_id(operand)
            .is_some_and(|id| self.needs_instructions(id) != NeedsInstructions::No)
    }

    /// Makes a constant from bitcode one that nothing can use, and says why.
    pub fn set_invalid_constant(&mut self, id: ConstId, problem: &'static str) {
        self.constants[id].kind = ConstKind::Poison;
        self.folds.invalid.insert(id, problem);
    }

    /// Whether [`Module::initializer_problem`] has an answer for this constant.
    pub fn is_unusable_constant(&self, id: ConstId) -> bool {
        self.needs_instructions(id) != NeedsInstructions::No
    }

    /// Whether [`Module::initializer_problem`] has an answer for any constant.
    #[inline]
    pub fn has_unusable_constants(&self) -> bool {
        !self.folds.removed.is_empty() || !self.folds.invalid.is_empty()
    }

    /// `BitcodeReader::getValueForInitializer`: why a global value cannot
    /// refer to this constant from bitcode, if so.
    pub fn initializer_problem(&self, id: ConstId) -> Option<String> {
        // An invalid constant with a removed operation has that one first.
        if let Some(operation) = self.folds.removed.get(&id) {
            return Some(format!(
                "Value referenced by initializer is an unsupported constant expression of type {operation}"
            ));
        }
        let problem = self.folds.invalid.get(&id)?;
        Some((*problem).to_string())
    }

    /// `UpgradeBitCastExpr`: old bitcode can cast a pointer to another
    /// address space with a `bitcast`.
    fn upgrade_bitcast(&mut self, ty: TypeId, expr: ConstExpr) -> ConstExpr {
        if let ConstExpr::Cast {
            op: CastOp::BitCast,
            value,
        } = expr
            && let (Type::Pointer(from), Type::Pointer(to)) =
                (self.types.get(value.ty), self.types.get(ty))
            && from != to
            && let Some(pointer) = operand_const_id(value)
        {
            let i64_ty = self.types.int(64);
            let address = self.const_cast(i64_ty, CastOp::PtrToInt, pointer);
            return ConstExpr::Cast {
                op: CastOp::IntToPtr,
                value: Operand::constant(i64_ty, address),
            };
        }
        expr
    }

    /// `Constant::isNullValue`.
    pub(crate) fn is_null_value(&self, id: ConstId) -> bool {
        matches!(
            self.constant(id).kind,
            ConstKind::Int(0)
                | ConstKind::Float(0)
                | ConstKind::Float128(0)
                | ConstKind::Null
                | ConstKind::ZeroInitializer
        )
    }

    fn is_undef_or_poison(&self, id: ConstId) -> bool {
        matches!(self.constant(id).kind, ConstKind::Undef | ConstKind::Poison)
    }

    fn is_poison(&self, id: ConstId) -> bool {
        matches!(self.constant(id).kind, ConstKind::Poison)
    }

    /// The value of a scalar integer constant. The bitcode reader stores a
    /// negative one sign-extended to 128 bits.
    fn int_value(&self, id: ConstId) -> Option<u128> {
        let constant = self.constant(id);
        match (&constant.kind, self.types.get(constant.ty)) {
            (ConstKind::Int(value), Type::Int(bits)) if *bits <= 128 => {
                Some(value & int_mask(*bits))
            }
            _ => None,
        }
    }

    fn vector_shape(&self, ty: TypeId) -> Option<(TypeId, u32, bool)> {
        match *self.types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => Some((elem, len, scalable)),
            _ => None,
        }
    }

    /// Takes the lanes of one vector from the budget.
    fn take_lanes(&mut self, lanes: u32) -> bool {
        let lanes = u64::from(lanes.saturating_sub(FREE_LANES));
        match self.folds.lanes_left.checked_sub(lanes) {
            Some(left) => {
                self.folds.lanes_left = left;
                true
            }
            None => false,
        }
    }

    /// `ConstantStruct::get`, `ConstantArray::get` and `ConstantVector::get`:
    /// all zero is `zeroinitializer` (a vector of null pointers is `null`),
    /// all undef is undef and all poison is poison; a mix of these stays.
    pub(crate) fn uniform_aggregate(&self, ty: TypeId, elements: &[ConstId]) -> Option<ConstKind> {
        let first = &self.constant(*elements.first()?).kind;
        let all = |same: &dyn Fn(ConstId) -> bool| elements[1..].iter().all(|id| same(*id));
        match first {
            ConstKind::Undef | ConstKind::Poison => {
                all(&|id| self.constant(id).kind == *first).then(|| first.clone())
            }
            _ if self.is_null_value(elements[0]) && all(&|id| self.is_null_value(id)) => {
                let pointers = matches!(self.types.get(ty), Type::Vector { elem, .. }
                    if matches!(self.types.get(*elem), Type::Pointer(_)));
                Some(if pointers {
                    ConstKind::Null
                } else {
                    ConstKind::ZeroInitializer
                })
            }
            _ => None,
        }
    }

    /// `ConstantVector::get`.
    fn const_vector(&mut self, ty: TypeId, lanes: Vec<ConstId>) -> ConstId {
        match self.uniform_aggregate(ty, &lanes) {
            Some(kind) => self.add_constant(Constant::new(ty, kind)),
            None => self.const_aggregate(ty, lanes),
        }
    }

    /// `ConstantVector::getSplat`: the vector `ty` with `value` in each lane,
    /// or None when the budget of lanes does not cover it.
    pub(crate) fn const_splat(&mut self, ty: TypeId, value: ConstId) -> Option<ConstId> {
        let (elem, len, scalable) = self.vector_shape(ty)?;
        if self.is_null_value(value) {
            return Some(self.const_null_value(ty));
        }
        if self.is_poison(value) {
            return Some(self.const_poison(ty));
        }
        if self.is_undef_or_poison(value) {
            return Some(self.const_undef(ty));
        }
        if let Some(&splat) = self.folds.splats.get(&(ty, value)) {
            return Some(splat);
        }
        if !scalable {
            if !self.take_lanes(len) {
                return None;
            }
            let splat = self.const_aggregate(ty, vec![value; len as usize]);
            self.folds.splats.insert((ty, value), splat);
            return Some(splat);
        }
        let poison = Operand::constant(ty, self.const_poison(ty));
        let i64_ty = self.types.int(64);
        let zero = self.const_int(i64_ty, 0);
        let insert = self.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::InsertElement {
                vector: poison,
                value: Operand::constant(elem, value),
                index: Operand::constant(i64_ty, zero),
            }),
        ));
        let i32_ty = self.types.int(32);
        let mask_ty = self.types.vector(i32_ty, len, true);
        let mask = self.const_zero(mask_ty);
        Some(self.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::ShuffleVector {
                lhs: Operand::constant(ty, insert),
                rhs: poison,
                mask: Operand::constant(mask_ty, mask),
            }),
        )))
    }

    /// `Constant::getSplatValue`: the one value in every lane of `vector`.
    fn splat_value(&mut self, vector: ConstId) -> Option<ConstId> {
        let long = matches!(&self.constant(vector).kind,
            ConstKind::Aggregate(lanes) if lanes.len() > SHORT_WALK);
        if !long {
            return self.find_splat_value(vector);
        }
        if let Some(value) = self.folds.splat_values.get(&vector) {
            return *value;
        }
        let value = self.find_splat_value(vector);
        self.folds.splat_values.insert(vector, value);
        value
    }

    fn find_splat_value(&mut self, vector: ConstId) -> Option<ConstId> {
        let constant = self.constant(vector);
        let (elem, _, _) = self.vector_shape(constant.ty)?;
        match &constant.kind {
            ConstKind::Poison => Some(self.const_poison(elem)),
            ConstKind::ZeroInitializer | ConstKind::Null => Some(self.const_null_value(elem)),
            // Bitcode can give a vector as one scalar for all lanes.
            kind @ (ConstKind::Int(_) | ConstKind::Float(_) | ConstKind::Float128(_)) => {
                let scalar = Constant::new(elem, kind.clone());
                Some(self.add_constant(scalar))
            }
            ConstKind::Aggregate(lanes) => {
                let first = *lanes.first()?;
                // Each record of bitcode has its own slot, equal or not.
                let same = |lane: ConstId| {
                    lane == first || self.constant(lane).kind == self.constant(first).kind
                };
                lanes[1..].iter().all(|lane| same(*lane)).then_some(first)
            }
            // The form of `const_splat` for a scalable vector.
            ConstKind::Expr(ConstExpr::ShuffleVector { lhs, rhs, mask }) => {
                let (lhs, rhs) = (operand_const_id(*lhs)?, operand_const_id(*rhs)?);
                let zero_mask = self.is_null_value(operand_const_id(*mask)?);
                let ConstKind::Expr(ConstExpr::InsertElement {
                    vector,
                    value,
                    index,
                }) = &self.constant(lhs).kind
                else {
                    return None;
                };
                let splat = zero_mask
                    && self.is_undef_or_poison(rhs)
                    && self.is_undef_or_poison(operand_const_id(*vector)?)
                    && self.int_value(operand_const_id(*index)?) == Some(0);
                splat.then(|| operand_const_id(*value)).flatten()
            }
            _ => None,
        }
    }

    /// `ConstantExpr::get` for a binary operation without flags.
    fn const_binary(&mut self, ty: TypeId, op: BinOp, lhs: ConstId, rhs: ConstId) -> ConstId {
        self.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::Binary {
                op,
                lhs: Operand::constant(ty, lhs),
                rhs: Operand::constant(ty, rhs),
                flags: 0,
            }),
        ))
    }

    /// The operands of `id` when it is an expression with this operation.
    fn binary_operands(&self, id: ConstId, op: BinOp) -> Option<(ConstId, ConstId)> {
        match &self.constant(id).kind {
            ConstKind::Expr(ConstExpr::Binary {
                op: found,
                lhs,
                rhs,
                ..
            }) if *found == op => Some((operand_const_id(*lhs)?, operand_const_id(*rhs)?)),
            _ => None,
        }
    }

    /// `ConstantFoldBinaryInstruction` for the three operations that are
    /// still constant expressions. Removed ones become instructions, which
    /// are not folded.
    ///
    /// `levels` bounds the look down the right-hand operands of `lhs`. LLVM
    /// follows them to the end: `(a + (b + (c + d))) + e` asks for
    /// `(b + (c + d)) + e`, and that for `(c + d) + e`. An answer from more
    /// than two levels below cannot fold the levels above it. At the end,
    /// `(p + q) + e` is `p + (q + e)`, which is another sum or, when `q + e`
    /// is zero, `p`; the level above then is `o + p`, a sum of two
    /// expressions.
    fn fold_binary(
        &mut self,
        ty: TypeId,
        op: BinOp,
        lhs: ConstId,
        rhs: ConstId,
        levels: u32,
    ) -> Option<ConstId> {
        if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Xor) {
            return None;
        }
        let commutes = op != BinOp::Sub;
        if commutes && self.is_null_value(lhs) {
            return Some(rhs);
        }
        if self.is_null_value(rhs) {
            return Some(lhs);
        }
        if self.is_poison(lhs) || self.is_poison(rhs) {
            return Some(self.const_poison(ty));
        }
        let shape = self.vector_shape(ty);
        if shape.is_none_or(|(_, _, scalable)| scalable) {
            let undefs = (self.is_undef_or_poison(lhs), self.is_undef_or_poison(rhs));
            match undefs {
                (true, true) if op == BinOp::Xor => return Some(self.const_null_value(ty)),
                (false, false) => {}
                _ => return Some(self.const_undef(ty)),
            }
        }
        match (self.int_value(lhs), self.int_value(rhs)) {
            (Some(lhs), Some(rhs)) => {
                let bits = self.types.get(ty).int_bits()?;
                let value = match op {
                    BinOp::Add => lhs.wrapping_add(rhs),
                    BinOp::Sub => lhs.wrapping_sub(rhs),
                    _ => lhs ^ rhs,
                };
                return Some(self.const_int(ty, value & int_mask(bits)));
            }
            // The integer goes to the right, and the flags are lost.
            (Some(_), None) if commutes => return Some(self.const_binary(ty, op, rhs, lhs)),
            _ => {}
        }
        if let Some((elem, len, scalable)) = shape {
            if let Some(rhs) = self.splat_value(rhs)
                && let Some(lhs) = self.splat_value(lhs)
            {
                let value = self.const_binary(elem, op, lhs, rhs);
                return self.const_splat(ty, value);
            }
            if !scalable {
                if !self.take_lanes(len) {
                    return None;
                }
                let mut lanes = Vec::with_capacity(len as usize);
                for index in 0..len {
                    let lhs = self.vector_lane(lhs, index);
                    let rhs = self.vector_lane(rhs, index);
                    lanes.push(self.const_binary(elem, op, lhs, rhs));
                }
                return Some(self.const_vector(ty, lanes));
            }
        }
        // (a + b) + c is a + (b + c) when b + c is no sum itself.
        if commutes
            && levels > 0
            && let Some((outer, inner)) = self.binary_operands(lhs, op)
            && let Some(inner) = self.fold_binary(ty, op, inner, rhs, levels - 1)
            && self.binary_operands(inner, op).is_none()
        {
            return Some(self.const_binary(ty, op, outer, inner));
        }
        if op != BinOp::Xor && matches!(self.types.get(ty), Type::Int(1)) {
            return Some(self.const_binary(ty, BinOp::Xor, lhs, rhs));
        }
        None
    }

    /// `ConstantFoldGetElementPtr`.
    fn fold_gep(&mut self, ty: TypeId, gep: &GepExpr) -> Option<ConstId> {
        let base = operand_const_id(gep.ptr)?;
        if gep.indices.is_empty() {
            return Some(base);
        }
        match self.constant(base).kind {
            ConstKind::Poison => return Some(self.const_poison(ty)),
            ConstKind::Undef => return Some(self.const_undef(ty)),
            _ => {}
        }
        // An `inrange` would be lost.
        let no_offset = gep.inrange.is_none()
            && gep.indices.iter().all(|index| {
                operand_const_id(index.value)
                    .is_some_and(|id| self.is_null_value(id) || self.is_undef_or_poison(id))
            });
        if !no_offset {
            None
        } else if self.constant(base).ty == ty {
            Some(base)
        } else {
            self.const_splat(ty, base)
        }
    }

    /// The lane that `index` selects from `vector`, as
    /// `ConstantFoldExtractElementInstruction` finds it.
    fn find_lane(&mut self, vector: ConstId, index: ConstId) -> Lane {
        let mut passed = Vec::new();
        let found = self.walk_to_lane(vector, index, &mut passed);
        if passed.len() > SHORT_WALK
            && let Some(lane) = self.int_value(index)
        {
            let left = FOUND_LANES.saturating_sub(self.folds.found_lanes.len());
            let steps = passed.iter().take(left).map(|vector| (*vector, lane));
            for step in steps {
                self.folds.found_lanes.insert(step, found);
            }
        }
        found
    }

    /// Goes down the `insertelement`s of other lanes, which end in `passed`.
    fn walk_to_lane(&mut self, vector: ConstId, index: ConstId, passed: &mut Vec<ConstId>) -> Lane {
        let mut vector = vector;
        loop {
            let constant = self.constant(vector);
            let Some((elem, len, scalable)) = self.vector_shape(constant.ty) else {
                return Lane::Unknown(vector);
            };
            if self.is_poison(vector) || self.is_undef_or_poison(index) {
                return Lane::Known(self.const_poison(elem));
            }
            if self.is_undef_or_poison(vector) {
                return Lane::Known(self.const_undef(elem));
            }
            let Some(lane) = self.int_value(index) else {
                return Lane::Unknown(vector);
            };
            let in_range = lane < u128::from(len);
            if !in_range && !scalable {
                return Lane::Known(self.const_poison(elem));
            }
            match &constant.kind {
                ConstKind::Expr(ConstExpr::Gep(_)) => return Lane::Gep(vector),
                ConstKind::Expr(ConstExpr::InsertElement {
                    vector: inner,
                    value,
                    index: at,
                }) => {
                    let (Some(inner), Some(value), Some(at)) = (
                        operand_const_id(*inner),
                        operand_const_id(*value),
                        operand_const_id(*at).and_then(|at| self.int_value(at)),
                    ) else {
                        return Lane::Unknown(vector);
                    };
                    if at == lane {
                        return Lane::Known(value);
                    }
                    if let Some(found) = self.folds.found_lanes.get(&(vector, lane)) {
                        return *found;
                    }
                    passed.push(vector);
                    vector = inner;
                }
                ConstKind::Aggregate(lanes) if in_range => {
                    return match lanes.get(lane as usize) {
                        Some(lane) => Lane::Known(*lane),
                        None => Lane::Unknown(vector),
                    };
                }
                kind => {
                    // `getAggregateElement` has the low 32 bits of the index.
                    // C++ has an expression for a scalable splat.
                    let same_in_all_lanes = matches!(kind, ConstKind::Undef | ConstKind::Poison)
                        || self.is_null_value(vector);
                    let in_range = in_range
                        || same_in_all_lanes
                            && u64::try_from(lane).is_ok_and(|lane| (lane as u32) < len);
                    let value = in_range.then(|| self.splat_value(vector)).flatten();
                    return value.map_or(Lane::Unknown(vector), Lane::Known);
                }
            }
        }
    }

    /// `ConstantFoldExtractElementInstruction`.
    fn fold_extract_element(&mut self, vector: ConstId, index: ConstId) -> Option<ConstId> {
        match self.find_lane(vector, index) {
            Lane::Unknown(at) if at == vector => None,
            _ => Some(self.extract_element(vector, index)),
        }
    }

    /// `ConstantExpr::getExtractElement`, without recursion for a lane of
    /// nested `getelementptr`.
    fn extract_element(&mut self, vector: ConstId, index: ConstId) -> ConstId {
        enum Step {
            Lane(ConstId),
            /// All lanes for this expression are found.
            Gep(ConstId),
        }
        let mut steps = vec![Step::Lane(vector)];
        let mut found = Vec::new();
        while let Some(step) = steps.pop() {
            let vector = match step {
                Step::Lane(vector) => match self.find_lane(vector, index) {
                    Lane::Known(value) => {
                        found.push(value);
                        continue;
                    }
                    Lane::Unknown(vector) => {
                        let vector_ty = self.constant(vector).ty;
                        let elem = self.types.vector_element(vector_ty).unwrap_or(vector_ty);
                        let index_ty = self.constant(index).ty;
                        found.push(self.constants.alloc(Constant::new(
                            elem,
                            ConstKind::Expr(ConstExpr::ExtractElement {
                                vector: Operand::constant(vector_ty, vector),
                                index: Operand::constant(index_ty, index),
                            }),
                        )));
                        continue;
                    }
                    Lane::Gep(vector) => {
                        if let Some(&lane) = self.folds.gep_lanes.get(&(vector, index)) {
                            found.push(lane);
                            continue;
                        }
                        steps.push(Step::Gep(vector));
                        vector
                    }
                },
                Step::Gep(vector) => vector,
            };
            let constant = self.constant(vector);
            let ConstKind::Expr(ConstExpr::Gep(gep)) = &constant.kind else {
                unreachable!("the steps of a getelementptr start at one");
            };
            let is_vector = |operand: Operand| self.vector_shape(operand.ty).is_some();
            let operands = std::iter::once(gep.ptr)
                .chain(gep.indices.iter().map(|index| index.value))
                .filter(|operand| is_vector(*operand))
                .filter_map(operand_const_id);
            if matches!(step, Step::Lane(_)) {
                // The last step runs first: the order of the operands.
                let first = steps.len();
                steps.extend(operands.map(Step::Lane));
                steps[first..].reverse();
                continue;
            }
            let count = operands.count();
            let vector_ty = constant.ty;
            let mut gep = gep.clone();
            let mut lanes = found.split_off(found.len() - count).into_iter();
            for operand in std::iter::once(&mut gep.ptr)
                .chain(gep.indices.iter_mut().map(|index| &mut index.value))
            {
                if self.vector_shape(operand.ty).is_some()
                    && let Some(lane) = lanes.next()
                {
                    *operand = Operand::constant(self.constant(lane).ty, lane);
                }
            }
            for index in &mut gep.indices {
                index.ty = index.value.ty;
            }
            let elem = self.types.vector_element(vector_ty).unwrap_or(vector_ty);
            let lane = self.add_constant(Constant::new(elem, ConstKind::Expr(ConstExpr::Gep(gep))));
            self.folds.gep_lanes.insert((vector, index), lane);
            found.push(lane);
        }
        found.pop().unwrap_or(vector)
    }

    /// One lane of a vector for a fold over all of them.
    fn vector_lane(&mut self, vector: ConstId, index: u32) -> ConstId {
        if let ConstKind::Aggregate(lanes) = &self.constant(vector).kind
            && let Some(lane) = lanes.get(index as usize)
        {
            return *lane;
        }
        let i32_ty = self.types.int(32);
        let index = self.const_int(i32_ty, u128::from(index));
        self.extract_element(vector, index)
    }

    /// `ConstantFoldInsertElementInstruction`.
    fn fold_insert_element(
        &mut self,
        ty: TypeId,
        vector: ConstId,
        value: ConstId,
        index: ConstId,
    ) -> Option<ConstId> {
        if self.is_undef_or_poison(index) {
            return Some(self.const_poison(ty));
        }
        if self.is_null_value(vector) && self.is_null_value(value) {
            return Some(vector);
        }
        let index = self.int_value(index)?;
        let (_, len, scalable) = self.vector_shape(ty)?;
        if scalable {
            return None;
        }
        if index >= u128::from(len) {
            return Some(self.const_poison(ty));
        }
        if matches!(self.constant(vector).kind, ConstKind::Expr(_)) || !self.take_lanes(len) {
            return None;
        }
        let mut lanes = self.known_lanes(vector)?;
        *lanes.get_mut(index as usize)? = value;
        Some(self.const_vector(ty, lanes))
    }

    /// The lanes of a fixed vector that is no expression.
    fn known_lanes(&mut self, vector: ConstId) -> Option<Vec<ConstId>> {
        let constant = self.constant(vector);
        let (elem, len, _) = self.vector_shape(constant.ty)?;
        let lane = match &constant.kind {
            ConstKind::Aggregate(lanes) => {
                return (lanes.len() == len as usize).then(|| lanes.clone());
            }
            ConstKind::Undef => self.const_undef(elem),
            _ => self.splat_value(vector)?,
        };
        Some(vec![lane; len as usize])
    }

    /// `ConstantFoldShuffleVectorInstruction`.
    fn fold_shuffle_vector(
        &mut self,
        ty: TypeId,
        lhs: ConstId,
        rhs: ConstId,
        mask: ConstId,
    ) -> Option<ConstId> {
        let (_, _, scalable) = self.vector_shape(ty)?;
        if self.is_undef_or_poison(mask) {
            return Some(self.const_poison(ty));
        }
        if self.is_null_value(mask) {
            let lane = self.vector_lane(lhs, 0);
            // A splat of a scalable vector is a shuffle itself.
            return (!scalable || self.is_null_value(lane) || self.is_undef_or_poison(lane))
                .then(|| self.const_splat(ty, lane))
                .flatten();
        }
        if scalable {
            return None;
        }
        let (elem, len, _) = self.vector_shape(self.constant(lhs).ty)?;
        let (_, mask_len, _) = self.vector_shape(self.constant(mask).ty)?;
        if !self.take_lanes(mask_len) {
            return None;
        }
        let mask = self.known_lanes(mask)?;
        let mut lanes = Vec::with_capacity(mask.len());
        for lane in mask {
            lanes.push(match self.int_value(lane) {
                Some(lane) => {
                    let lane = u32::try_from(lane).ok()?;
                    let (vector, lane) = match lane.checked_sub(len) {
                        None => (lhs, lane),
                        Some(lane) if lane < len => (rhs, lane),
                        Some(_) => return None,
                    };
                    self.vector_lane(vector, lane)
                }
                None if self.is_undef_or_poison(lane) => self.const_poison(elem),
                None => return None,
            });
        }
        Some(self.const_vector(ty, lanes))
    }
}

/// Casts: `ConstantFoldCastInstruction`, `foldConstantCastPair` and
/// `FoldBitCast`.
impl Module {
    /// `ConstantExpr::getCast`.
    fn const_cast(&mut self, ty: TypeId, op: CastOp, value: ConstId) -> ConstId {
        let value = Operand::constant(self.constant(value).ty, value);
        self.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::Cast { op, value }),
        ))
    }

    /// `ConstantFoldCastInstruction` for the casts that are still constant
    /// expressions.
    fn fold_cast(&mut self, ty: TypeId, op: CastOp, value: ConstId) -> Option<ConstId> {
        if !is_supported_cast_op(op) {
            return None;
        }
        let source_ty = self.constant(value).ty;
        if op == CastOp::BitCast && source_ty == ty {
            return Some(value);
        }
        if self.is_poison(value) {
            return Some(self.const_poison(ty));
        }
        if self.is_undef_or_poison(value) {
            return Some(self.const_undef(ty));
        }
        if self.is_null_value(value) && op != CastOp::AddrSpaceCast {
            return Some(self.const_null_value(ty));
        }
        if let ConstKind::Expr(ConstExpr::Cast { op: first, value }) = self.constant(value).kind
            && let Some(inner) = operand_const_id(value)
        {
            let inner_ty = self.constant(inner).ty;
            if let Some(op) = self.cast_pair(first, op, inner_ty, source_ty, ty)
                // Two bitcasts also become one from a pointer to a vector of
                // several pointers, which castIsValid rejects; LLVM then
                // fails an assertion in ConstantExpr::getCast. Keep the pair
                // instead: divergence D-0001 (docs/rust-native/divergences.md).
                && (inner_ty == ty || crate::verify::cast_is_valid(self, op, inner_ty, ty))
            {
                return Some(self.const_cast(ty, op, inner));
            }
        }
        if let (Some((_, len, scalable)), Some((elem, to_len, to_scalable))) =
            (self.vector_shape(source_ty), self.vector_shape(ty))
            && (len, scalable) == (to_len, to_scalable)
        {
            return self.fold_cast_lanes(ty, op, value, elem, len, scalable);
        }
        match op {
            CastOp::Trunc => {
                let bits = self.types.get(ty).int_bits().filter(|bits| *bits <= 128)?;
                let value = self.int_value(value)?;
                Some(self.const_int(ty, value & int_mask(bits)))
            }
            CastOp::BitCast => self.fold_bitcast(ty, value),
            _ => None,
        }
    }

    /// A cast between vectors with the same number of lanes casts each one.
    fn fold_cast_lanes(
        &mut self,
        ty: TypeId,
        op: CastOp,
        value: ConstId,
        elem: TypeId,
        len: u32,
        scalable: bool,
    ) -> Option<ConstId> {
        if let Some(&folded) = self.folds.casts.get(&(op, value, ty)) {
            return Some(folded);
        }
        let folded = if let Some(splat) = self.splat_value(value) {
            let lane = self.const_cast(elem, op, splat);
            self.const_splat(ty, lane)?
        } else {
            if scalable || !self.take_lanes(len) {
                return None;
            }
            let mut lanes = Vec::with_capacity(len as usize);
            let mut last: Option<(ConstId, ConstId)> = None;
            for index in 0..len {
                let lane = self.vector_lane(value, index);
                let cast = match last {
                    Some((from, to)) if from == lane => to,
                    _ => self.const_cast(elem, op, lane),
                };
                last = Some((lane, cast));
                lanes.push(cast);
            }
            self.const_vector(ty, lanes)
        };
        self.folds.casts.insert((op, value, ty), folded);
        Some(folded)
    }

    /// The one cast from `src` to `dst` that does what `first` from `src` to
    /// `mid` and `second` from `mid` to `dst` do:
    /// `CastInst::isEliminableCastPair` without a data layout.
    fn cast_pair(
        &self,
        first: CastOp,
        second: CastOp,
        src: TypeId,
        mid: TypeId,
        dst: TypeId,
    ) -> Option<CastOp> {
        use CastOp::{AddrSpaceCast, BitCast, IntToPtr, PtrToAddr, PtrToInt, Trunc};
        let is_vector = |ty: TypeId| self.vector_shape(ty).is_some();
        let addrspace = |ty: TypeId| match self.types.get(self.scalar_type(ty)) {
            Type::Pointer(addrspace) => Some(*addrspace),
            _ => None,
        };
        let is_byte = |ty: TypeId| matches!(self.types.get(self.scalar_type(ty)), Type::Byte(_));
        let changes_shape = first == BitCast && is_vector(src) != is_vector(mid)
            || second == BitCast && is_vector(mid) != is_vector(dst);
        if changes_shape && (first, second) != (BitCast, BitCast) {
            return None;
        }
        let folds = match (first, second) {
            (Trunc | PtrToInt, Trunc) => return Some(first),
            (Trunc | PtrToInt | PtrToAddr, BitCast) => {
                return (!is_vector(src) && self.types.get(dst).is_integer()).then_some(first);
            }
            (IntToPtr | AddrSpaceCast, BitCast) => {
                return addrspace(dst).is_some().then_some(first);
            }
            (BitCast, Trunc | IntToPtr) => self.types.get(src).is_integer(),
            (BitCast, PtrToInt | AddrSpaceCast) => addrspace(src).is_some(),
            (BitCast, PtrToAddr) => {
                if addrspace(src).is_none() {
                    // The address is the whole pointer.
                    let bits = |ty: TypeId| self.primitive_bits(ty);
                    return (bits(src) == bits(dst)).then_some(BitCast);
                }
                true
            }
            (AddrSpaceCast, AddrSpaceCast) => {
                return Some(if addrspace(src) == addrspace(dst) {
                    BitCast
                } else {
                    AddrSpaceCast
                });
            }
            // A pointer that goes through a byte to an integer or to another
            // address space keeps both casts.
            (BitCast, BitCast) => match (addrspace(src), addrspace(dst)) {
                (None, None) => true,
                (Some(src), Some(dst)) => src == dst,
                _ => is_byte(src) || is_byte(dst),
            },
            _ => false,
        };
        folds.then_some(second)
    }

    fn scalar_type(&self, ty: TypeId) -> TypeId {
        self.types.vector_element(ty).unwrap_or(ty)
    }

    /// `Type::getPrimitiveSizeInBits`: 0 for a pointer.
    fn primitive_bits(&self, ty: TypeId) -> u64 {
        let scalar = match self.types.get(self.scalar_type(ty)) {
            Type::Int(bits) | Type::Byte(bits) => u64::from(*bits),
            Type::Float(kind) => u64::from(kind.bits()),
            _ => 0,
        };
        let lanes = self.vector_shape(ty).map_or(1, |(_, len, _)| len);
        scalar * u64::from(lanes)
    }

    fn bitcast_scalar(&self, ty: TypeId) -> BitcastScalar {
        match self.types.get(self.scalar_type(ty)) {
            Type::Int(bits) => BitcastScalar::Int(*bits),
            Type::Byte(bits) => BitcastScalar::Byte(*bits),
            Type::Float(kind) => BitcastScalar::Float(*kind),
            Type::Pointer(_) => BitcastScalar::Pointer,
            _ => BitcastScalar::Other,
        }
    }

    /// The bits of a scalar integer, byte or floating-point constant.
    fn scalar_bits(&self, value: ConstId) -> Option<u128> {
        let constant = self.constant(value);
        let bits = match constant.kind {
            ConstKind::Int(bits) | ConstKind::Float128(bits) => bits,
            ConstKind::Float(bits) => u128::from(bits),
            _ => return None,
        };
        let width = match self.types.get(constant.ty) {
            Type::Int(width) | Type::Byte(width) if *width <= 128 => *width,
            Type::Float(kind) => kind.bits(),
            _ => return None,
        };
        Some(bits & int_mask(width))
    }

    /// A constant of scalar type `ty` (integer, byte or floating point) with
    /// these bits.
    fn scalar_of_bits(&mut self, ty: TypeId, bits: u128) -> Option<ConstId> {
        match *self.types.get(ty) {
            Type::Int(width) | Type::Byte(width) => {
                Some(self.const_int(ty, bits & int_mask(width)))
            }
            Type::Float(kind @ (FloatKind::X86Fp80 | FloatKind::Fp128 | FloatKind::PpcFp128)) => {
                Some(self.const_float128(ty, bits & int_mask(kind.bits())))
            }
            Type::Float(kind) => {
                Some(self.const_float_bits(ty, (bits & int_mask(kind.bits())) as u64))
            }
            _ => None,
        }
    }

    /// `Constant::isAllOnesValue`: an integer, byte or floating-point value
    /// with every bit set, or a splat of one.
    fn is_all_ones_value(&mut self, value: ConstId) -> bool {
        let scalar = if self.vector_shape(self.constant(value).ty).is_some() {
            self.splat_value(value)
        } else {
            Some(value)
        };
        scalar.is_some_and(|scalar| {
            let ty = self.constant(scalar).ty;
            let ones = int_mask(self.primitive_bits(ty) as u32);
            self.scalar_bits(scalar) == Some(ones)
        })
    }

    /// `FoldBitCast`: `value` is not poison, undef or null and has another
    /// type and another number of lanes than `ty`.
    fn fold_bitcast(&mut self, ty: TypeId, value: ConstId) -> Option<ConstId> {
        let source_ty = self.constant(value).ty;
        let (source, target) = (self.bitcast_scalar(source_ty), self.bitcast_scalar(ty));
        let source_is_vector = self.vector_shape(source_ty).is_some();
        let target_is_vector = self.vector_shape(ty).is_some();
        if target != BitcastScalar::Pointer && self.is_all_ones_value(value) {
            // None above 128 bits, the widest value a constant holds: the
            // expression stays, and C++ folds it.
            if matches!(target, BitcastScalar::Int(bits) | BitcastScalar::Byte(bits) if bits > 128)
            {
                return None;
            }
            let ones = self.scalar_of_bits(self.scalar_type(ty), u128::MAX)?;
            return if target_is_vector {
                self.const_splat(ty, ones)
            } else {
                Some(ones)
            };
        }
        // FoldBitCast reads ConstantInt, ConstantByte and ConstantFP values
        // (and splats of the last two); anything else, an expression above
        // all, stays as it is.
        let scalar = if source_is_vector {
            if matches!(source, BitcastScalar::Int(_)) {
                return None;
            }
            self.splat_value(value)?
        } else {
            value
        };
        let mut bits = self.scalar_bits(scalar)?;
        if !source_is_vector && target_is_vector {
            // A scalar becomes a vector of one lane first, which folds when
            // the target has one lane too.
            let one = self.types.intern(Type::Vector {
                elem: source_ty,
                len: 1,
                scalable: false,
            });
            let vector = self.const_aggregate(one, vec![value]);
            return Some(self.const_cast(ty, CastOp::BitCast, vector));
        }
        // The vectors of one width have one number of lanes and are cast
        // lane by lane.
        if target_is_vector {
            return None;
        }
        // LLVM's APInt of a ppc_fp128 has the two doubles in the other order
        // than llvm-rs keeps them.
        let swap_halves = |bits: u128| bits.rotate_left(64);
        let is_ppc = |scalar| scalar == BitcastScalar::Float(FloatKind::PpcFp128);
        let width = |scalar| match scalar {
            BitcastScalar::Int(bits) | BitcastScalar::Byte(bits) => Some(bits),
            BitcastScalar::Float(kind) => Some(kind.bits()),
            _ => None,
        };
        if let (BitcastScalar::Float(_), BitcastScalar::Float(_), false) =
            (source, target, source_is_vector)
        {
            // Half and bfloat, or fp128 and ppc_fp128.
            if is_ppc(source) != is_ppc(target) {
                bits = swap_halves(bits);
            }
            return self.scalar_of_bits(ty, bits);
        }
        let fits = match (source, target) {
            // C++ keeps a scalar one: `isPPC_FP128Ty` is false for a vector.
            (BitcastScalar::Float(FloatKind::PpcFp128), _) if !source_is_vector => false,
            (BitcastScalar::Float(_), BitcastScalar::Int(_) | BitcastScalar::Byte(_))
            | (BitcastScalar::Int(_), BitcastScalar::Byte(_))
            | (BitcastScalar::Byte(_), BitcastScalar::Int(_)) => true,
            (BitcastScalar::Int(_) | BitcastScalar::Byte(_), BitcastScalar::Float(_)) => {
                !is_ppc(target)
            }
            _ => false,
        };
        if !fits || width(source) != width(target) {
            return None;
        }
        if is_ppc(source) {
            bits = swap_halves(bits);
        }
        self.scalar_of_bits(ty, bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inst::GepIndex;

    /// Without lanes left, a vector operation stays as it is, unless its
    /// vectors are small: divergence D-0054.
    #[test]
    fn a_vector_over_the_budget_does_not_fold() {
        let mut module = Module::new();
        module.folds.lanes_left = 0;
        let i8_ty = module.types.int(8);
        let one = module.add_constant(Constant::new(i8_ty, ConstKind::Int(1)));
        for (len, folds) in [(FREE_LANES, true), (FREE_LANES + 1, false)] {
            let ty = module.types.vector(i8_ty, len, false);
            assert_eq!(module.const_splat(ty, one).is_some(), folds);
            let pointers = module.types.pointer();
            let pointers = module.types.vector(pointers, len, false);
            let mut indices = [GepIndex {
                ty: i8_ty,
                value: Operand::constant(i8_ty, one),
            }];
            module.normalize_gep_indices(i8_ty, pointers, &mut indices);
            assert_eq!(indices[0].ty, if folds { ty } else { i8_ty });
        }
    }
}
