//! `Verifier::visitInstruction`'s self-reference check and
//! `Verifier::verifyDominatesUse`, with a dominator tree built from the CFG.

use llvm_rust_support::Error;

use crate::function::{BlockId, FuncId, Function};
use crate::inst::{CallData, InstId, InstKind, Instruction};
use crate::module::Module;
use crate::value::{Operand, OperandKind};
use crate::verify::{Dump, VerifyError, push_dumps};

const UNREACHABLE: u32 = u32::MAX;

/// The dominator tree of one function, over the blocks reachable from entry.
struct Dominators {
    /// `tin`/`tout` intervals over the dominator tree.
    tin: Vec<u32>,
    tout: Vec<u32>,
    preds: Vec<Vec<BlockId>>,
}

impl Dominators {
    fn new(function: &Function) -> Self {
        let count = function.blocks.len();
        let mut succs = vec![Vec::new(); count];
        let mut preds = vec![Vec::new(); count];
        for (id, block) in function.blocks.iter() {
            let Some(&terminator) = block.insts.last() else {
                continue;
            };
            let Some(instruction) = function.insts.try_get(terminator) else {
                continue;
            };
            for successor in successors(&instruction.kind) {
                if successor.index() < count {
                    succs[id.index()].push(successor);
                    preds[successor.index()].push(id);
                }
            }
        }

        let mut order = vec![UNREACHABLE; count];
        let Some(entry) = function.entry() else {
            return Self {
                tin: vec![UNREACHABLE; count],
                tout: vec![0; count],
                preds,
            };
        };
        let mut postorder = Vec::new();
        let mut visited = vec![false; count];
        let mut stack = vec![(entry, false)];
        while let Some((block, done)) = stack.pop() {
            if done {
                postorder.push(block);
                continue;
            }
            if visited[block.index()] {
                continue;
            }
            visited[block.index()] = true;
            stack.push((block, true));
            for &successor in succs[block.index()].iter().rev() {
                if !visited[successor.index()] {
                    stack.push((successor, false));
                }
            }
        }
        postorder.reverse();
        for (number, block) in postorder.iter().enumerate() {
            order[block.index()] = number as u32;
        }

        let mut idom = vec![None; count];
        idom[entry.index()] = Some(entry);
        if postorder.len() > 1 {
            let mut changed = true;
            while changed {
                changed = false;
                for &block in &postorder[1..] {
                    let mut new_idom = None;
                    for &pred in &preds[block.index()] {
                        if idom[pred.index()].is_none() {
                            continue;
                        }
                        new_idom = Some(match new_idom {
                            None => pred,
                            Some(current) => intersect(pred, current, &idom, &order),
                        });
                    }
                    if let Some(new_idom) = new_idom
                        && idom[block.index()] != Some(new_idom)
                    {
                        idom[block.index()] = Some(new_idom);
                        changed = true;
                    }
                }
            }
        }
        let mut children = vec![Vec::new(); count];
        for &block in &postorder[1..] {
            if let Some(parent) = idom[block.index()] {
                children[parent.index()].push(block);
            }
        }
        let mut tin = vec![UNREACHABLE; count];
        let mut tout = vec![0; count];
        let mut timer = 0u32;
        let mut stack = vec![(entry, false)];
        while let Some((block, done)) = stack.pop() {
            if done {
                tout[block.index()] = timer;
                timer += 1;
                continue;
            }
            tin[block.index()] = timer;
            timer += 1;
            stack.push((block, true));
            for &child in &children[block.index()] {
                stack.push((child, false));
            }
        }
        Self { tin, tout, preds }
    }

    fn reachable(&self, block: BlockId) -> bool {
        self.tin
            .get(block.index())
            .is_some_and(|&tin| tin != UNREACHABLE)
    }

    fn dominates_block(&self, a: BlockId, b: BlockId) -> bool {
        if a == b {
            return true;
        }
        if !self.reachable(a) || !self.reachable(b) {
            return false;
        }
        self.tin[a.index()] <= self.tin[b.index()] && self.tout[b.index()] <= self.tout[a.index()]
    }

    /// `DominatorTree::dominates(const BasicBlockEdge &, const Use &)`.
    fn dominates_edge(
        &self,
        start: BlockId,
        end: BlockId,
        user: InstId,
        use_block: BlockId,
        phi_pred: Option<BlockId>,
        function: &Function,
    ) -> bool {
        if phi_pred == Some(start)
            && use_block == end
            && matches!(function.insts[user].kind, InstKind::Phi { .. })
        {
            return true;
        }
        if !self.dominates_block(end, use_block) {
            return false;
        }
        let Some(preds) = self.preds.get(end.index()) else {
            return false;
        };
        if preds.len() == 1 {
            return true;
        }
        let mut seen_start = false;
        for &pred in preds {
            if pred == start {
                if seen_start {
                    return false;
                }
                seen_start = true;
                continue;
            }
            if !self.dominates_block(end, pred) {
                return false;
            }
        }
        true
    }

    /// `DominatorTree::dominates(const Value *, const Use &)` for an
    /// instruction definition.
    #[allow(clippy::too_many_arguments)]
    fn dominates_use(
        &self,
        def: InstId,
        def_block: BlockId,
        user: InstId,
        user_block: BlockId,
        phi_pred: Option<BlockId>,
        def_pos: u32,
        user_pos: u32,
        function: &Function,
    ) -> bool {
        let use_block = phi_pred.unwrap_or(user_block);
        if !self.reachable(use_block) {
            return true;
        }
        if !self.reachable(def_block) {
            return false;
        }
        if let InstKind::Invoke { normal_dest, .. } = function.insts[def].kind {
            return self.dominates_edge(
                def_block,
                normal_dest,
                user,
                use_block,
                phi_pred,
                function,
            );
        }
        if def_block != use_block {
            return self.dominates_block(def_block, use_block);
        }
        if matches!(function.insts[user].kind, InstKind::Phi { .. }) {
            return true;
        }
        def_pos < user_pos
    }
}

fn intersect(mut a: BlockId, mut b: BlockId, idom: &[Option<BlockId>], order: &[u32]) -> BlockId {
    while a != b {
        while order[a.index()] > order[b.index()] {
            a = idom[a.index()].expect("reachable block has an immediate dominator");
        }
        while order[b.index()] > order[a.index()] {
            b = idom[b.index()].expect("reachable block has an immediate dominator");
        }
    }
    a
}

fn successors(kind: &InstKind) -> Vec<BlockId> {
    match kind {
        InstKind::Br { dest } => vec![*dest],
        InstKind::CondBr {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        InstKind::Switch { default, cases, .. } => {
            let mut successors = Vec::with_capacity(cases.len() + 1);
            successors.push(*default);
            successors.extend(cases.iter().map(|(_, block)| *block));
            successors
        }
        InstKind::IndirectBr { destinations, .. } => destinations.to_vec(),
        InstKind::CallBr {
            default_dest,
            indirect_dests,
            ..
        } => {
            let mut successors = Vec::with_capacity(indirect_dests.len() + 1);
            successors.push(*default_dest);
            successors.extend(indirect_dests.iter().copied());
            successors
        }
        InstKind::Invoke {
            normal_dest,
            unwind_dest,
            ..
        } => vec![*normal_dest, *unwind_dest],
        InstKind::CatchSwitch { data } => {
            let mut successors = data.handlers.clone();
            if let Some(unwind) = data.unwind_dest {
                successors.push(unwind);
            }
            successors
        }
        InstKind::CatchRet { successor, .. } => vec![*successor],
        InstKind::CleanupRet { unwind_dest, .. } => unwind_dest.iter().copied().collect(),
        _ => Vec::new(),
    }
}

/// Calls `visit` for every value operand, with the incoming block for a PHI.
fn for_each_operand(instruction: &Instruction, mut visit: impl FnMut(Operand, Option<BlockId>)) {
    fn call(data: &CallData, visit: &mut impl FnMut(Operand, Option<BlockId>)) {
        visit(data.callee, None);
        for &arg in &data.args {
            visit(arg, None);
        }
        for bundle in &data.operand_bundles {
            for &input in &bundle.inputs {
                visit(input, None);
            }
        }
    }
    match &instruction.kind {
        InstKind::Binary { lhs, rhs, .. }
        | InstKind::ICmp { lhs, rhs, .. }
        | InstKind::FCmp { lhs, rhs, .. } => {
            visit(*lhs, None);
            visit(*rhs, None);
        }
        InstKind::FNeg { value, .. }
        | InstKind::Cast { value, .. }
        | InstKind::Freeze { value }
        | InstKind::Resume { value }
        | InstKind::VaArg { list: value, .. }
        | InstKind::IndirectBr { address: value, .. } => visit(*value, None),
        InstKind::Alloca { count, .. } => {
            if let Some(count) = count {
                visit(*count, None);
            }
        }
        InstKind::Load { ptr, .. } => visit(*ptr, None),
        InstKind::Store { value, ptr, .. } => {
            visit(*value, None);
            visit(*ptr, None);
        }
        InstKind::AtomicRmw { ptr, value, .. } => {
            visit(*ptr, None);
            visit(*value, None);
        }
        InstKind::CmpXchg { data } => {
            visit(data.ptr, None);
            visit(data.cmp, None);
            visit(data.new, None);
        }
        InstKind::Gep { ptr, indices, .. } => {
            visit(*ptr, None);
            for index in indices.iter() {
                visit(index.value, None);
            }
        }
        InstKind::Call { data, .. }
        | InstKind::CallBr { data, .. }
        | InstKind::Invoke { data, .. } => call(data, &mut visit),
        InstKind::LandingPad { clauses, .. } => {
            for (_, value) in clauses {
                visit(*value, None);
            }
        }
        InstKind::CatchSwitch { data } => {
            if let Some(parent) = data.parent_pad {
                visit(parent, None);
            }
        }
        InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
            if let Some(parent) = parent_pad {
                visit(*parent, None);
            }
            for &arg in args.iter() {
                visit(arg, None);
            }
        }
        InstKind::CatchRet { catch_pad, .. } => visit(*catch_pad, None),
        InstKind::CleanupRet { cleanup_pad, .. } => visit(*cleanup_pad, None),
        InstKind::Phi { incoming, .. } => {
            for &(value, block) in incoming {
                visit(value, Some(block));
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            ..
        } => {
            visit(*cond, None);
            visit(*on_true, None);
            visit(*on_false, None);
        }
        InstKind::Ret { value } => {
            if let Some(value) = value {
                visit(*value, None);
            }
        }
        InstKind::CondBr { cond, .. } => visit(*cond, None),
        InstKind::Switch { value, .. } => visit(*value, None),
        InstKind::ExtractValue { aggregate, .. } => visit(*aggregate, None),
        InstKind::InsertValue { data } => {
            visit(data.aggregate, None);
            visit(data.value, None);
        }
        InstKind::ExtractElement { vector, index } => {
            visit(*vector, None);
            visit(*index, None);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            visit(*vector, None);
            visit(*value, None);
            visit(*index, None);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            visit(*first, None);
            visit(*second, None);
            visit(*mask, None);
        }
        InstKind::Br { .. } | InstKind::Unreachable | InstKind::Fence { .. } => {}
    }
}

fn push_pair(
    errors: &mut Vec<VerifyError>,
    message: &str,
    function: FuncId,
    first: InstId,
    second: Option<InstId>,
) {
    let mut error = Error::verify(message);
    let mut dumps = vec![Dump::Inst(function, first, None)];
    if let Some(second) = second {
        dumps.push(Dump::Inst(function, second, None));
    }
    push_dumps(&mut error, &dumps);
    errors.push(error);
}

/// Checks every instruction of `function` for self references and for
/// definitions that do not dominate their uses.
pub(crate) fn verify_function(
    _module: &Module,
    function_id: FuncId,
    function: &Function,
    errors: &mut Vec<VerifyError>,
) {
    let dominators = Dominators::new(function);
    let mut block_of = vec![None; function.insts.len()];
    let mut position = vec![0u32; function.insts.len()];
    for (block_id, block) in function.blocks.iter() {
        for (index, &inst_id) in block.insts.iter().enumerate() {
            if inst_id.index() < block_of.len() {
                block_of[inst_id.index()] = Some(block_id);
                position[inst_id.index()] = index as u32;
            }
        }
    }

    for (block_id, block) in function.blocks.iter() {
        for &inst_id in &block.insts {
            let Some(instruction) = function.insts.try_get(inst_id) else {
                continue;
            };
            let is_phi = matches!(instruction.kind, InstKind::Phi { .. });
            let mut reported_self = false;
            let mut reported_dominance = false;
            for_each_operand(instruction, |operand, phi_pred| {
                let OperandKind::Local(local) = operand.kind() else {
                    return;
                };
                if local as usize >= function.locals.len() {
                    return;
                }
                let Some(def) = function.local(local).def() else {
                    return;
                };
                if def == inst_id {
                    if !is_phi && !reported_self && dominators.reachable(block_id) {
                        push_pair(
                            errors,
                            "Only PHI nodes may reference their own value!",
                            function_id,
                            inst_id,
                            None,
                        );
                        reported_self = true;
                    }
                    return;
                }
                if reported_dominance {
                    return;
                }
                let Some(def_block) = block_of.get(def.index()).copied().flatten() else {
                    return;
                };
                if !dominators.dominates_use(
                    def,
                    def_block,
                    inst_id,
                    block_id,
                    phi_pred,
                    position[def.index()],
                    position[inst_id.index()],
                    function,
                ) {
                    push_pair(
                        errors,
                        "Instruction does not dominate all uses!",
                        function_id,
                        def,
                        Some(inst_id),
                    );
                    reported_dominance = true;
                }
            });
        }
    }
}
