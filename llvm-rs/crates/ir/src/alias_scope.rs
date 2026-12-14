//! Auto-upgrade of alias-scope domains (C++ `UpgradeAliasScopeList` in
//! AutoUpgrade.cpp).
//!
//! A domain used to be `!{name}` or `!{name, !"description"}`. LLVM now
//! requires an `i1` second operand, the domain's disjoint flag, so old
//! domains become `!{name, i1 false}` and `!{name, i1 false, !"description"}`.
//! The upgrade rebuilds every scope list reached from an `!alias.scope` or
//! `!noalias` attachment and from the argument of
//! `llvm.experimental.noalias.scope.decl`, as `llvm-as` does after parsing
//! (`UpgradeInstructionMetadata`) and the bitcode reader does for each
//! attachment and call. Nodes reached some other way keep their old form.

use llvm_rust_support::{FastHashMap, FastHashSet};

use crate::debug::DebugKind;
use crate::function::FuncId;
use crate::inst::InstKind;
use crate::module::{ConstantKey, Metadata, MetadataId, MetadataOperand, Module};
use crate::value::OperandKind;

const SCOPE_DECL: &str = "llvm.experimental.noalias.scope.decl";

impl Module {
    /// Upgrades the alias-scope domains that instructions reach; see the
    /// module documentation. Costs one pass over the instructions that have
    /// metadata, plus the calls to the scope declaration intrinsic.
    pub fn upgrade_alias_scope_domains(&mut self) {
        let decl_symbol = self.intern(SCOPE_DECL);
        let decl = self.function_named(decl_symbol);
        let mut upgrader = ScopeUpgrader::default();
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for function_id in function_ids {
            let inst_ids: Vec<_> = self.functions[function_id].inst_metadata.ids().collect();
            for inst_id in inst_ids {
                let attachments = self.functions[function_id]
                    .inst_metadata
                    .metadata_other_than_dbg(inst_id);
                if !attachments
                    .iter()
                    .any(|attachment| is_scope_kind(&attachment.kind))
                {
                    continue;
                }
                let mut attachments = attachments.to_vec();
                let mut changed = false;
                for attachment in &mut attachments {
                    if is_scope_kind(&attachment.kind) {
                        let upgraded = upgrader.list(self, attachment.node);
                        changed |= upgraded != attachment.node;
                        attachment.node = upgraded;
                    }
                }
                if changed {
                    self.functions[function_id]
                        .inst_metadata
                        .set_metadata_other_than_dbg(inst_id, attachments);
                }
            }
            let Some(decl) = decl else {
                continue;
            };
            let calls: Vec<_> = self.functions[function_id]
                .insts
                .iter()
                .filter_map(|(inst_id, inst)| match &inst.kind {
                    InstKind::Call { data, .. }
                        if data.callee.kind() == OperandKind::Function(decl) =>
                    {
                        match data.args.first().map(|arg| arg.kind()) {
                            Some(OperandKind::Metadata(list)) => Some((inst_id, list)),
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .collect();
            for (inst_id, list) in calls {
                let upgraded = upgrader.list(self, list);
                if upgraded == list {
                    continue;
                }
                if let InstKind::Call { data, .. } =
                    &mut self.functions[function_id].insts[inst_id].kind
                    && let Some(arg) = data.args.first_mut()
                {
                    arg.set_kind(OperandKind::Metadata(upgraded));
                }
            }
        }
    }
}

fn is_scope_kind(kind: &str) -> bool {
    kind == "alias.scope" || kind == "noalias"
}

/// One upgrade run: like the C++ `DenseMap`, a single map from every list,
/// scope and domain that was rebuilt to its replacement, and an index of the
/// uniqued tuples so that a rebuilt tuple equal to an existing one is that
/// one (`MDNode::get`).
///
/// C++ reads a list again for every instruction that has it, so many
/// instructions that share a wide list cost their product. Here a list that
/// needed no upgrade is remembered, until one of its scopes gains an entry
/// in the map, as a node used in two roles can: C++ would then read the
/// replacement. Each list is read at most twice, and a scope or domain that
/// needs no upgrade costs the same whatever its width.
#[derive(Default)]
struct ScopeUpgrader {
    upgraded: FastHashMap<MetadataId, MetadataId>,
    unchanged_lists: FastHashSet<MetadataId>,
    /// For each scope in an unchanged list, the lists to read again once the
    /// scope gains an entry in `upgraded`.
    lists_of_scope: FastHashMap<MetadataId, Vec<MetadataId>>,
    uniqued: Option<FastHashMap<Vec<OperandKey>, MetadataId>>,
}

impl ScopeUpgrader {
    /// `UpgradeAliasScopeList`.
    fn list(&mut self, module: &mut Module, list: MetadataId) -> MetadataId {
        if let Some(&upgrade) = self.upgraded.get(&list) {
            return upgrade;
        }
        if self.unchanged_lists.contains(&list) {
            return list;
        }
        let Some(operands) = tuple_operands(module, list) else {
            return list;
        };
        let mut new_operands = Vec::with_capacity(operands.len());
        let mut scopes = Vec::new();
        let mut changed = false;
        for operand in operands {
            let new = match node_operand(module, &operand) {
                Some(scope) => {
                    let upgraded = self.scope(module, scope);
                    if upgraded == scope {
                        scopes.push(scope);
                        operand
                    } else {
                        changed = true;
                        MetadataOperand::Node(upgraded)
                    }
                }
                None => operand,
            };
            new_operands.push(new);
        }
        if !changed {
            // A scope that gained an entry while this list was read makes
            // the next read differ, as in C++: do not remember the list.
            if !scopes.iter().any(|scope| self.upgraded.contains_key(scope)) {
                for scope in scopes {
                    self.lists_of_scope.entry(scope).or_default().push(list);
                }
                self.unchanged_lists.insert(list);
            }
            return list;
        }
        let upgrade = self.uniqued_node(module, new_operands);
        self.record(list, upgrade);
        upgrade
    }

    /// `upgradeAliasScope`.
    fn scope(&mut self, module: &mut Module, scope: MetadataId) -> MetadataId {
        if let Some(&upgrade) = self.upgraded.get(&scope) {
            return upgrade;
        }
        // Extract domain, or leave invalid scope to the verifier.
        if operand_count(module, scope).is_none_or(|count| count < 2) {
            return scope;
        }
        let Some(domain) =
            operand_at(module, scope, 1).and_then(|operand| node_operand(module, &operand))
        else {
            return scope;
        };
        let upgraded_domain = self.domain(module, domain);
        if upgraded_domain == domain {
            return scope;
        }
        let Some(mut operands) = tuple_operands(module, scope) else {
            return scope;
        };
        operands[1] = MetadataOperand::Node(upgraded_domain);
        let upgrade = self.rebuild(module, scope, operands);
        self.record(scope, upgrade);
        upgrade
    }

    /// `upgradeAliasScopeDomain`.
    fn domain(&mut self, module: &mut Module, domain: MetadataId) -> MetadataId {
        let Some(count) = operand_count(module, domain) else {
            return domain;
        };
        let had_description = count == 2;
        // Already upgraded, or invalid and left to the verifier.
        if count == 0
            || count > 2
            || (had_description
                && operand_at(module, domain, 1)
                    .is_some_and(|operand| is_constant_int(module, &operand)))
        {
            return domain;
        }
        if let Some(&upgrade) = self.upgraded.get(&domain) {
            return upgrade;
        }
        let Some(operands) = tuple_operands(module, domain) else {
            return domain;
        };
        let i1 = module.types.int(1);
        let zero = module.const_int(i1, 0);
        let disjoint = module.add_metadata_value(i1, zero);
        let mut new_operands = Vec::with_capacity(3);
        new_operands.push(operands[0].clone());
        new_operands.push(MetadataOperand::Inline(disjoint));
        if had_description {
            new_operands.push(operands[1].clone());
        }
        let upgrade = self.rebuild(module, domain, new_operands);
        self.record(domain, upgrade);
        upgrade
    }

    /// Enters a replacement in the map, and forgets the unchanged lists that
    /// would now read it.
    fn record(&mut self, old: MetadataId, new: MetadataId) {
        self.upgraded.insert(old, new);
        if let Some(lists) = self.lists_of_scope.remove(&old) {
            for list in lists {
                self.unchanged_lists.remove(&list);
            }
        }
    }

    /// `rebuildScopeOrDomainNode`: always a tuple. A node named by a
    /// reference to itself becomes a distinct node that names itself; any
    /// other keeps whether it was distinct.
    fn rebuild(
        &mut self,
        module: &mut Module,
        old: MetadataId,
        mut operands: Vec<MetadataOperand>,
    ) -> MetadataId {
        let names_itself = matches!(
            operands[0],
            MetadataOperand::Node(id) | MetadataOperand::Inline(id) if id == old
        );
        if !names_itself {
            let distinct = match module.metadata(old) {
                Metadata::Node { distinct, .. } => *distinct,
                Metadata::Debug(node) => node.distinct,
                _ => false,
            };
            return if distinct {
                module.add_metadata(Metadata::Node {
                    distinct: true,
                    operands,
                })
            } else {
                self.uniqued_node(module, operands)
            };
        }
        operands[0] = MetadataOperand::Null;
        let new = module.add_metadata(Metadata::Node {
            distinct: true,
            operands,
        });
        if let Metadata::Node { operands, .. } = module.metadata.get_mut(new) {
            operands[0] = MetadataOperand::Node(new);
        }
        new
    }

    /// `MDNode::get`: the uniqued tuple with these operands, existing or new.
    fn uniqued_node(&mut self, module: &mut Module, operands: Vec<MetadataOperand>) -> MetadataId {
        // Only live nodes count: uniquing leaves merged duplicates behind.
        let uniqued = self.uniqued.get_or_insert_with(|| {
            let mut index = FastHashMap::default();
            for id in module.ordered_metadata() {
                if let Metadata::Node {
                    distinct: false,
                    operands,
                } = module.metadata(id)
                {
                    index.entry(operands_key(module, operands)).or_insert(id);
                }
            }
            index
        });
        let key = operands_key(module, &operands);
        if let Some(&id) = uniqued.get(&key) {
            return id;
        }
        let id = module.add_metadata(Metadata::Node {
            distinct: false,
            operands,
        });
        uniqued.insert(key, id);
        id
    }
}

/// An operand as `MDNode::get` compares it. C++ has one
/// `ConstantAsMetadata` per constant, so a constant compares by its value:
/// the bitcode reader gives each decoded value its own entry, which must
/// match the `i1 false` an upgrade adds.
#[derive(Clone, PartialEq, Eq, Hash)]
enum OperandKey {
    Constant(ConstantKey),
    Other(MetadataOperand),
}

fn operands_key(module: &Module, operands: &[MetadataOperand]) -> Vec<OperandKey> {
    operands
        .iter()
        .map(|operand| {
            if let MetadataOperand::Inline(id) | MetadataOperand::Node(id) = operand
                && let Metadata::Value { value, .. } = module.metadata(*id)
                && let Some(key) = ConstantKey::new(module.constant(*value))
            {
                OperandKey::Constant(key)
            } else {
                OperandKey::Other(operand.clone())
            }
        })
        .collect()
}

/// The operands of a node that can be a list, scope or domain, as C++
/// `MDNode::operands` lists them: a tuple, or a `!GenericDINode` (header
/// first). Other specialized nodes are left to the verifier.
fn tuple_operands(module: &Module, id: MetadataId) -> Option<Vec<MetadataOperand>> {
    let count = operand_count(module, id)?;
    (0..count)
        .map(|index| operand_at(module, id, index))
        .collect()
}

/// The number of operands `tuple_operands` lists, without copying them.
fn operand_count(module: &Module, id: MetadataId) -> Option<usize> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => Some(operands.len()),
        Metadata::Debug(node) => match &node.kind {
            DebugKind::Generic {
                header, operands, ..
            } => {
                // A header that is not a string does not parse in C++; the
                // verifier reports it, so the node is not rebuilt away.
                if header.is_some_and(|id| !matches!(module.metadata(id), Metadata::String(_))) {
                    return None;
                }
                Some(1 + operands.len())
            }
            _ => None,
        },
        _ => None,
    }
}

/// Operand `index` of what `tuple_operands` lists, without copying the rest.
fn operand_at(module: &Module, id: MetadataId, index: usize) -> Option<MetadataOperand> {
    match module.metadata(id) {
        Metadata::Node { operands, .. } => operands.get(index).cloned(),
        Metadata::Debug(node) => match &node.kind {
            DebugKind::Generic {
                header, operands, ..
            } => {
                let Some(index) = index.checked_sub(1) else {
                    return Some(match *header {
                        Some(id) => MetadataOperand::Inline(id),
                        None => MetadataOperand::Null,
                    });
                };
                operands.get(index).map(|&operand| {
                    if is_node(module, operand) {
                        MetadataOperand::Node(operand)
                    } else {
                        MetadataOperand::Inline(operand)
                    }
                })
            }
            _ => None,
        },
        _ => None,
    }
}

fn is_node(module: &Module, id: MetadataId) -> bool {
    matches!(
        module.metadata(id),
        Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
    )
}

/// `dyn_cast<MDNode>` of an operand.
fn node_operand(module: &Module, operand: &MetadataOperand) -> Option<MetadataId> {
    match operand {
        MetadataOperand::Node(id) | MetadataOperand::Inline(id) if is_node(module, *id) => {
            Some(*id)
        }
        _ => None,
    }
}

/// `mdconst::hasa<ConstantInt>`.
fn is_constant_int(module: &Module, operand: &MetadataOperand) -> bool {
    let (MetadataOperand::Node(id) | MetadataOperand::Inline(id)) = operand else {
        return false;
    };
    let Metadata::Value { value, .. } = module.metadata(*id) else {
        return false;
    };
    matches!(
        module.constant(*value).kind,
        crate::constant::ConstKind::Int(_)
    )
}
