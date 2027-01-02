//! The checks of `Verifier::visitIntrinsicCall` for the garbage collection
//! intrinsics: `llvm.gcroot`, `llvm.gcread` and `llvm.gcwrite`, and the
//! statepoints with their `gc.relocate` and `gc.result`.

use std::rc::Rc;

use llvm_rust_support::{Error, FastHashMap};

use crate::constant::ConstKind;
use crate::function::{BlockId, FuncId, Function, LocalId};
use crate::inst::{CallData, CastOp, InstId, InstKind};
use crate::intrinsic_types::Intrinsic;
use crate::module::{Module, for_each_operand};
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};
use crate::verify::{Dump, VerifyError, for_each_edge, push_dumps};
use crate::verify_attrs::{AttrCheckCache, ELEMENTTYPE, RETURNED, SRET};
use crate::verify_intrinsics::{Call, integer, is_pointer_or_pointer_vector};

const STATEPOINT: &str = "llvm.experimental.gc.statepoint";
const NO_GC: &str = "Enclosing function does not use GC.";

/// What the checks of the calls of one function need to know about others of
/// its instructions. It is made once for a function with such a call.
#[derive(Default)]
pub(crate) struct GcFacts {
    /// The block of each landing pad.
    pads: FastHashMap<InstId, BlockId>,
    /// The one block before a landing pad's, or `None` if there are more.
    before_pads: FastHashMap<BlockId, Option<BlockId>>,
    /// An instruction that must not use the token of a statepoint, and
    /// whether it is a call.
    misuses: FastHashMap<InstId, (InstId, bool)>,
}

impl GcFacts {
    fn new(module: &Module, function: &Function) -> Self {
        let mut facts = Self::default();
        let mut statepoints: FastHashMap<LocalId, InstId> = FastHashMap::default();
        for (block, data) in function.blocks.iter() {
            for &inst in &data.insts {
                let kind = &function.insts[inst].kind;
                if matches!(kind, InstKind::LandingPad { .. }) {
                    facts.pads.insert(inst, block);
                    facts.before_pads.insert(block, None);
                } else if statepoint(module, function, inst).is_some()
                    && let Some(token) = function.inst_result(inst)
                {
                    statepoints.insert(token, inst);
                }
            }
        }
        let mut edges: FastHashMap<BlockId, (BlockId, bool)> = FastHashMap::default();
        for_each_edge(function, |dest, source| {
            if facts.before_pads.contains_key(&dest) {
                let (first, only) = edges.entry(dest).or_insert((source, true));
                *only &= *first == source;
            }
        });
        for (dest, (source, only)) in edges {
            facts.before_pads.insert(dest, only.then_some(source));
        }
        if statepoints.is_empty() {
            return facts;
        }
        // C++ reports the first wrong use, and a new use comes first in the
        // list of uses.
        let insts = function
            .blocks_in_order()
            .flat_map(|(_, block)| &block.insts);
        for &inst in insts {
            let kind = &function.insts[inst].kind;
            let is_call = matches!(kind, InstKind::Call { .. });
            let is_allowed = is_call
                && matches!(
                    intrinsic_name(module, function, inst),
                    Some("llvm.experimental.gc.relocate" | "llvm.experimental.gc.result")
                );
            if is_allowed {
                continue;
            }
            for_each_operand(kind, |operand| {
                if let OperandKind::Local(local) = operand.kind()
                    && let Some(&statepoint) = statepoints.get(&local)
                {
                    facts.misuses.insert(statepoint, (inst, is_call));
                }
            });
        }
        facts
    }
}

/// The facts of the function that is checked now, and the values behind the
/// casts in it. Many roots can name the end of one long chain.
#[derive(Default)]
pub(crate) struct GcChecks {
    facts: Option<(FuncId, Rc<GcFacts>)>,
    stripped: (Option<FuncId>, FastHashMap<LocalId, Operand>),
}

impl GcChecks {
    fn facts(&mut self, module: &Module, id: FuncId) -> Rc<GcFacts> {
        if let Some((known, facts)) = &self.facts
            && *known == id
        {
            return Rc::clone(facts);
        }
        let facts = Rc::new(GcFacts::new(module, &module.functions[id]));
        self.facts = Some((id, Rc::clone(&facts)));
        facts
    }
}

/// The name of the intrinsic that an instruction calls, without its types.
fn intrinsic_name(module: &Module, function: &Function, inst: InstId) -> Option<&'static str> {
    let (InstKind::Call { data, .. }
    | InstKind::Invoke { data, .. }
    | InstKind::CallBr { data, .. }) = &function.insts[inst].kind
    else {
        return None;
    };
    called_intrinsic(module, data)
}

fn called_intrinsic(module: &Module, data: &CallData) -> Option<&'static str> {
    let OperandKind::Function(callee) = data.callee.kind() else {
        return None;
    };
    let name = module.name(module.functions.try_get(callee)?.name);
    if !name.starts_with("llvm.") {
        return None;
    }
    Intrinsic::lookup(name).map(Intrinsic::base_name)
}

/// The call of an instruction that is a statepoint.
fn statepoint<'a>(module: &Module, function: &'a Function, inst: InstId) -> Option<&'a CallData> {
    match &function.insts[inst].kind {
        InstKind::Call { data, .. }
        | InstKind::Invoke { data, .. }
        | InstKind::CallBr { data, .. }
            if called_intrinsic(module, data) == Some(STATEPOINT) =>
        {
            Some(data)
        }
        _ => None,
    }
}

/// Whether the strategy of a collector says that it manages a pointer. The
/// strategies that do not use statepoints have no opinion.
fn is_gc_pointer(module: &Module, gc: &str, ty: TypeId) -> bool {
    let ty = match module.types.get(ty) {
        Type::Vector { elem, .. } => module.types.get(*elem),
        other => other,
    };
    !matches!(gc, "statepoint-example" | "coreclr") || matches!(ty, Type::Pointer(1))
}

impl Call<'_> {
    fn caller_gc(&self) -> Option<&str> {
        let gc = self.function().gc()?;
        Some(gc.as_str()).filter(|gc| !gc.is_empty())
    }

    /// `Value::stripPointerCasts` for an argument.
    fn strip_pointer_casts(&self, checked: &mut AttrCheckCache, mut value: Operand) -> Operand {
        let function = self.function();
        if checked.gc.stripped.0 != Some(self.caller) {
            checked.gc.stripped = (Some(self.caller), FastHashMap::default());
        }
        let mut passed = Vec::new();
        while let OperandKind::Local(local) = value.kind() {
            if let Some(known) = checked.gc.stripped.1.get(&local) {
                value = *known;
                break;
            }
            let Some(def) = function.local(local).def() else {
                break;
            };
            let source = match &function.insts[def].kind {
                InstKind::Cast {
                    op: CastOp::BitCast | CastOp::AddrSpaceCast,
                    value,
                    ..
                } => *value,
                InstKind::Gep { ptr, indices, .. }
                    if indices.iter().all(|index| {
                        crate::verify::gep_struct_index(self.module, &index.value) == Some(0)
                    }) =>
                {
                    *ptr
                }
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => {
                    match checked.argument_with(self.module, data, RETURNED) {
                        Some(index) => data.args[index],
                        None => break,
                    }
                }
                _ => break,
            };
            // A value that is based on itself, in a block that nothing
            // reaches, is its own base.
            checked.gc.stripped.1.insert(local, value);
            passed.push(local);
            value = source;
        }
        for local in passed {
            checked.gc.stripped.1.insert(local, value);
        }
        value
    }

    /// `Intrinsic::gcroot`.
    pub(crate) fn gcroot(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        let function = self.function();
        let base = self.strip_pointer_casts(checked, *self.data.args.first()?);
        let root = *self.data.args.get(1)?;
        let alloca = match base.kind() {
            OperandKind::Local(local) => function.local(local).def(),
            _ => None,
        };
        let Some(InstKind::Alloca { elem_ty, .. }) = alloca.map(|def| &function.insts[def].kind)
        else {
            return Some(self.call_error("llvm.gcroot parameter #1 must be an alloca."));
        };
        if matches!(
            root.kind(),
            OperandKind::Local(_) | OperandKind::Metadata(_)
        ) {
            return Some(self.call_error("llvm.gcroot parameter #2 must be a constant."));
        }
        let is_null = matches!(root.kind(), OperandKind::Const(id)
        if matches!(
            self.module.constant(id).kind,
            ConstKind::Null | ConstKind::ZeroInitializer
        ));
        if is_null && !matches!(self.module.types.get(*elem_ty), Type::Pointer(_)) {
            return Some(self.call_error(
                "llvm.gcroot parameter #1 must either be a pointer alloca, or argument #2 \
                 must be a non-null constant.",
            ));
        }
        self.gc_access()
    }

    /// `Intrinsic::gcwrite` and `Intrinsic::gcread` only need a collector.
    pub(crate) fn gc_access(&self) -> Option<VerifyError> {
        self.caller_gc().is_none().then(|| self.call_error(NO_GC))
    }

    /// `Verifier::verifyStatepoint`.
    pub(crate) fn gc_statepoint(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        if self.caller_gc().is_none() {
            return Some(self.call_error(NO_GC));
        }
        match self.statepoint_error(checked) {
            Err(message) => Some(self.call_error(message)),
            Ok(()) => {
                let facts = checked.gc.facts(self.module, self.caller);
                let (user, is_call) = *facts.misuses.get(&self.inst_id)?;
                let mut error = self.call_error(if is_call {
                    "gc.result or gc.relocate are the only value uses of a gc.statepoint"
                } else {
                    "illegal use of statepoint token"
                });
                push_dumps(&mut error, &[Dump::Inst(self.caller, user, None)]);
                Some(error)
            }
        }
    }

    fn statepoint_error(&self, checked: &mut AttrCheckCache) -> Result<(), &'static str> {
        let ensure = |holds: bool, message| if holds { Ok(()) } else { Err(message) };
        let module = self.module;
        let args = &self.data.args;
        // The number that an argument must be; C++ reads it as an `int`.
        let number = |index: usize| {
            let value = args.get(index).and_then(|arg| integer(module, *arg));
            value.map(|value| value as u32 as i32)
        };
        let memory = checked.call_memory(module, self.data);
        ensure(
            memory.reads_and_writes_all(),
            "gc.statepoint must read and write all memory to preserve reordering restrictions \
             required by safepoint semantics",
        )?;
        ensure(
            number(1) >= Some(0),
            "gc.statepoint number of patchable bytes must be positive",
        )?;
        let target = checked
            .argument_type(module, self.data, 2, ELEMENTTYPE)
            .ok_or("gc.statepoint callee argument must have elementtype attribute")?;
        let Type::Function {
            ret,
            params,
            varargs,
        } = module.types.get(target)
        else {
            return Err("gc.statepoint callee elementtype must be function type");
        };
        let count = number(3)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or("gc.statepoint number of arguments to underlying call must be positive")?;
        if *varargs {
            ensure(
                count >= params.len(),
                "gc.statepoint mismatch in number of vararg call args",
            )?;
            ensure(
                module.types.get(*ret).is_void(),
                "gc.statepoint doesn't support wrapping non-void vararg functions yet",
            )?;
        } else {
            ensure(
                count == params.len(),
                "gc.statepoint mismatch in number of call args",
            )?;
        }
        // `StatepointFlags::MaskAll`.
        ensure(
            number(4).is_some_and(|flags| flags & !3 == 0),
            "unknown flag used in gc.statepoint flags argument",
        )?;
        for (index, param) in params.iter().enumerate() {
            // C++ reads past the arguments when there are too few of them
            // (divergence D-0061).
            ensure(
                args.get(5 + index).is_some_and(|arg| arg.ty == *param),
                "gc.statepoint call argument does not match wrapped function type",
            )?;
            if *varargs {
                let attrs = self.data.arg_attrs.get(5 + index);
                ensure(
                    !attrs.is_some_and(|attrs| checked.facts(module, attrs).has(SRET)),
                    "Attribute 'sret' cannot be used for vararg call arguments!",
                )?;
            }
        }
        let constant = |index: usize| args.get(index).and_then(|arg| integer(module, *arg));
        let transitions = constant(5 + count)
            .ok_or("gc.statepoint number of transition arguments must be constant integer")?;
        ensure(
            transitions as u32 == 0,
            "gc.statepoint w/inline transition bundle is deprecated",
        )?;
        let deopt = constant(6 + count)
            .ok_or("gc.statepoint number of deoptimization arguments must be constant integer")?;
        ensure(
            deopt as u32 == 0,
            "gc.statepoint w/inline deopt operands is deprecated",
        )?;
        ensure(args.len() == 7 + count, "gc.statepoint too many arguments")
    }

    /// Whether the token argument is `undef` or `poison`.
    fn token_is_undef(&self) -> bool {
        matches!(self.data.args.first().map(|arg| arg.kind()), Some(OperandKind::Const(id))
            if matches!(self.module.constant(id).kind, ConstKind::Undef | ConstKind::Poison))
    }

    /// The instruction that makes the token argument.
    fn token_definition(&self) -> Option<InstId> {
        match self.data.args.first()?.kind() {
            OperandKind::Local(local) => self.function().local(local).def(),
            _ => None,
        }
    }

    /// `Intrinsic::experimental_gc_result`.
    pub(crate) fn gc_result(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        if self.caller_gc().is_none() {
            return Some(self.call_error(NO_GC));
        }
        if self.token_is_undef() {
            return None;
        }
        let statepoint = self
            .token_definition()
            .and_then(|def| statepoint(self.module, self.function(), def));
        let Some(statepoint) = statepoint else {
            let mut error = self.call_error("gc.result operand #1 must be from a statepoint");
            push_dumps(&mut error, &[self.argument_dump(0)]);
            return Some(error);
        };
        // A statepoint with another type has an error of its own.
        let target = checked.argument_type(self.module, statepoint, 2, ELEMENTTYPE)?;
        let Type::Function { ret, .. } = self.module.types.get(target) else {
            return None;
        };
        (*ret != self.data.ret_ty)
            .then(|| self.call_error("gc.result result type does not match wrapped callee"))
    }

    /// `Intrinsic::experimental_gc_relocate`.
    pub(crate) fn gc_relocate(&self, checked: &mut AttrCheckCache) -> Option<VerifyError> {
        let module = self.module;
        let function = self.function();
        if !is_pointer_or_pointer_vector(module, self.data.ret_ty) {
            let message = "gc.relocate must return a pointer or a vector of pointers";
            return Some(self.call_error(message));
        }
        let def = self.token_definition();
        let pad = def.filter(|def| {
            let kind = &function.insts[*def].kind;
            matches!(kind, InstKind::LandingPad { .. })
        });
        let statepoint = if let Some(pad) = pad {
            // The landing pad of a statepoint that is invoked.
            let on_block = |message: &str, block: BlockId| {
                let mut error = Error::verify(message);
                push_dumps(&mut error, &[Dump::Block(self.caller, block)]);
                Some(error)
            };
            let facts = checked.gc.facts(module, self.caller);
            let block = *facts.pads.get(&pad)?;
            let Some(&Some(before)) = facts.before_pads.get(&block) else {
                return on_block("safepoints should have unique landingpads", block);
            };
            let terminator = function.blocks[before].insts.last();
            match terminator.and_then(|last| statepoint(module, function, *last)) {
                Some(data) => Some(data),
                None => return on_block("gc relocate should be linked to a statepoint", before),
            }
        } else {
            let data = def.and_then(|def| statepoint(module, function, def));
            if data.is_none() && !self.token_is_undef() {
                let message = "gc relocate is incorrectly tied to the statepoint";
                let mut error = self.call_error(message);
                push_dumps(&mut error, &[self.argument_dump(0)]);
                return Some(error);
            }
            data
        };
        let index = |at: usize| {
            let value = self.data.args.get(at).and_then(|arg| integer(module, *arg));
            value.map(|value| usize::try_from(value).unwrap_or(usize::MAX))
        };
        let Some(base) = index(1) else {
            return Some(self.call_error("gc.relocate operand #2 must be integer offset"));
        };
        let Some(derived) = index(2) else {
            return Some(self.call_error("gc.relocate operand #3 must be integer offset"));
        };
        let statepoint = statepoint?;
        let live = statepoint
            .operand_bundles
            .iter()
            .find(|bundle| bundle.tag == "gc-live");
        // Without the bundle, the numbers are those of arguments, which C++
        // does not check (divergence D-0061).
        let values = live.map_or(&statepoint.args, |bundle| &bundle.inputs);
        let Some(base) = values.get(base) else {
            let message = "gc.relocate: statepoint base index out of bounds";
            return Some(self.call_error(message));
        };
        let Some(derived) = values.get(derived) else {
            let message = "gc.relocate: statepoint derived index out of bounds";
            return Some(self.call_error(message));
        };
        let gc = self.caller_gc().unwrap_or_default();
        let message = if [base, derived]
            .iter()
            .any(|value| !is_pointer_or_pointer_vector(module, value.ty))
        {
            "gc.relocate: relocated value must be a pointer"
        } else if self.data.ret_ty != derived.ty {
            "gc.relocate: must return the type of the relocated value"
        } else if !is_gc_pointer(module, gc, base.ty) || !is_gc_pointer(module, gc, derived.ty) {
            "gc.relocate: relocated value must be a gc pointer"
        } else {
            return None;
        };
        Some(self.call_error(message))
    }
}
