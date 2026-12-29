//! Gives equal metadata nodes one identity, as the uniquing of `MDNode` does.
//!
//! C++ compares a node whenever one of its operands is resolved. Here all are
//! resolved, and what is left is a congruence closure: two nodes with the same
//! fields and the same operands are one, and so are then the nodes that have
//! them as operands. The nodes known to be one are a class. A node's hash is a
//! sum over its operands, so a merge changes the hash of each user in constant
//! time, and the smaller class gets the number of the larger one: each use
//! changes at most log(n) times.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

use llvm_rust_support::{Arena, FastHashMap, FastHashSet, FastHasher};

use crate::debug::DebugKind;
use crate::module::{Metadata, MetadataId, MetadataOperand};
use crate::verify_debug::{SP_FLAG_DEFINITION, TAG_MEMBER};

const NONE: u32 = u32::MAX;

/// What makes two members of a type with an identifier one, whatever their
/// other fields are (`MDNodeSubsetEqualImpl`). The scope is a class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum OdrMember {
    Member {
        scope: u32,
        name: MetadataId,
    },
    Declaration {
        scope: u32,
        linkage_name: MetadataId,
        template_params: Option<u32>,
    },
}

/// Finds the nodes of `ids` that are equal to another one: pairs of the node to
/// drop and the one to keep. Makes a node distinct that has itself as an operand
/// after that.
///
/// `rank` is the order in which the nodes were defined. `ids` are the nodes that
/// are left, and have each other as operands.
pub(crate) fn merge_equal_nodes(
    metadata: &mut Arena<Metadata>,
    ids: &[MetadataId],
    rank: impl Fn(MetadataId) -> usize,
) -> Vec<(MetadataId, MetadataId)> {
    if !may_have_equal_nodes(metadata, ids) {
        return Vec::new();
    }
    let mut classes = Classes::new(metadata, ids, rank);
    classes.close();
    let Classes {
        dropped,
        self_references,
        ..
    } = &classes;
    let merged = dropped
        .iter()
        .map(|&id| (id, classes.representative(id)))
        .collect();
    let self_references = self_references.clone();
    for id in self_references {
        match metadata.get_mut(id) {
            Metadata::Node { distinct, .. } | Metadata::Location { distinct, .. } => {
                *distinct = true;
            }
            Metadata::Debug(node) => node.distinct = true,
            _ => {}
        }
    }
    merged
}

/// Whether two nodes have one hash. Most modules have no such nodes.
fn may_have_equal_nodes(metadata: &Arena<Metadata>, ids: &[MetadataId]) -> bool {
    let mut seen = FastHashSet::default();
    let mut members = FastHashSet::default();
    for &id in ids {
        let mut hasher = FastHasher::default();
        match metadata.get(id) {
            Metadata::Node {
                distinct: false,
                operands,
            } => {
                operands.len().hash(&mut hasher);
                for operand in operands {
                    operand.child().hash(&mut hasher);
                }
            }
            Metadata::Debug(node) if !node.distinct => {
                hash_kind(&node.kind, &mut hasher);
                if let Some(member) = odr_member(metadata, &node.kind, |id| id.raw())
                    && !members.insert(member)
                {
                    return true;
                }
            }
            Metadata::Location {
                distinct: false,
                location,
            } => location.hash(&mut hasher),
            _ => continue,
        }
        if !seen.insert(hasher.finish()) {
            return true;
        }
    }
    false
}

/// Clears what `MDNodeKeyImpl::isKeyOf` does not compare.
fn clear_ignored_fields(kind: &mut DebugKind) {
    if let DebugKind::FixedPointType { tag, encoding, .. } = kind {
        (*tag, *encoding) = (0, 0);
    }
}

fn hash_kind(kind: &DebugKind, hasher: &mut FastHasher) {
    if matches!(kind, DebugKind::FixedPointType { .. }) {
        let mut kind = kind.clone();
        clear_ignored_fields(&mut kind);
        kind.hash(hasher);
    } else {
        kind.hash(hasher);
    }
}

fn is_identified_composite(metadata: &Arena<Metadata>, id: MetadataId) -> bool {
    let Metadata::Debug(node) = metadata.get(id) else {
        return false;
    };
    let DebugKind::CompositeType {
        identifier: Some(identifier),
        ..
    } = &node.kind
    else {
        return false;
    };
    matches!(metadata.get(*identifier), Metadata::String(text) if !text.is_empty())
}

fn odr_member(
    metadata: &Arena<Metadata>,
    kind: &DebugKind,
    class: impl Fn(MetadataId) -> u32,
) -> Option<OdrMember> {
    let (scope, member) = match *kind {
        DebugKind::DerivedType {
            tag: TAG_MEMBER,
            name: Some(name),
            scope: Some(scope),
            ..
        } => {
            let member = OdrMember::Member {
                scope: class(scope),
                name,
            };
            (scope, member)
        }
        DebugKind::Subprogram {
            scope: Some(scope),
            linkage_name: Some(linkage_name),
            template_params,
            sp_flags,
            ..
        } if sp_flags & SP_FLAG_DEFINITION == 0 => {
            let member = OdrMember::Declaration {
                scope: class(scope),
                linkage_name,
                template_params: template_params.map(class),
            };
            (scope, member)
        }
        _ => return None,
    };
    is_identified_composite(metadata, scope).then_some(member)
}

/// Mixes the bits of a number, as SplitMix64 does.
fn mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// The part of an operand in a node's hash. The place of the operand is in
/// `weight`.
fn operand_hash(weight: u64, class: u32) -> u64 {
    weight.wrapping_mul(mix(u64::from(class)))
}

/// A node that has another one as an operand.
struct Use {
    user: u32,
    /// The next use of the same class.
    next: u32,
    weight: u64,
}

struct Class {
    first_use: u32,
    last_use: u32,
    uses: u32,
    representative: u32,
}

struct Classes<'a> {
    metadata: &'a Arena<Metadata>,
    /// The number of a node's class is where this ends.
    parent: Vec<u32>,
    classes: Vec<Class>,
    uses: Vec<Use>,
    hashes: Vec<u64>,
    /// The nodes that can be equal to another one: not the distinct ones, and
    /// not the ones that were dropped.
    is_uniqued: Vec<bool>,
    /// When the nodes that have it as an operand get the one that it is in the
    /// end: when it was defined, or when another node took its place.
    settled: Vec<usize>,
    queue: VecDeque<MetadataId>,
    is_queued: Vec<bool>,
    dropped: Vec<MetadataId>,
    self_references: Vec<MetadataId>,
}

impl<'a> Classes<'a> {
    fn new(
        metadata: &'a Arena<Metadata>,
        ids: &[MetadataId],
        rank: impl Fn(MetadataId) -> usize,
    ) -> Self {
        let count = metadata.len();
        let mut this = Self {
            metadata,
            parent: (0..count as u32).collect(),
            classes: (0..count as u32)
                .map(|representative| Class {
                    first_use: NONE,
                    last_use: NONE,
                    uses: 0,
                    representative,
                })
                .collect(),
            uses: Vec::new(),
            hashes: vec![0; count],
            is_uniqued: vec![false; count],
            // A string or a value is there from the start.
            settled: metadata
                .iter()
                .map(|(id, node)| if node.is_node() { rank(id) } else { 0 })
                .collect(),
            queue: VecDeque::with_capacity(ids.len()),
            is_queued: vec![false; count],
            dropped: Vec::new(),
            self_references: Vec::new(),
        };
        let mut refs = Vec::new();
        for &id in ids {
            this.add_node(id, &mut refs);
        }
        this
    }

    fn add_node(&mut self, id: MetadataId, refs: &mut Vec<MetadataId>) {
        let any = MetadataId::from_raw(0);
        let mut hasher = FastHasher::default();
        refs.clear();
        let mut hash = 0u64;
        match self.metadata.get(id) {
            Metadata::Node {
                distinct: false,
                operands,
            } => {
                operands.len().hash(&mut hasher);
                for (place, operand) in operands.iter().enumerate() {
                    if let Some(child) = operand.child() {
                        hash = hash.wrapping_add(self.add_use(id, place, child));
                    }
                }
            }
            Metadata::Debug(node) if !node.distinct => {
                node.push_metadata_refs(refs);
                let mut kind = node.kind.clone();
                kind.remap_metadata_refs(|_| any);
                hash_kind(&kind, &mut hasher);
            }
            Metadata::Location {
                distinct: false,
                location,
            } => {
                location.push_metadata_refs(refs);
                let mut location = *location;
                location.remap_metadata_refs(|_| any);
                location.hash(&mut hasher);
            }
            _ => return,
        }
        for (place, &child) in refs.iter().enumerate() {
            hash = hash.wrapping_add(self.add_use(id, place, child));
        }
        self.hashes[id.index()] = hash.wrapping_add(mix(hasher.finish()));
        self.is_uniqued[id.index()] = true;
        self.enqueue(id);
    }

    /// Notes an operand, and returns its part of the hash.
    fn add_use(&mut self, user: MetadataId, place: usize, child: MetadataId) -> u64 {
        let weight = mix(!(place as u64)) | 1;
        // Strings and values are unique.
        if self.metadata.get(child).is_node() {
            let class = &mut self.classes[child.index()];
            let index = self.uses.len() as u32;
            self.uses.push(Use {
                user: user.raw(),
                next: class.first_use,
                weight,
            });
            if class.first_use == NONE {
                class.last_use = index;
            }
            class.first_use = index;
            class.uses += 1;
        }
        operand_hash(weight, child.raw())
    }

    fn enqueue(&mut self, id: MetadataId) {
        if !core::mem::replace(&mut self.is_queued[id.index()], true) {
            self.queue.push_back(id);
        }
    }

    /// The number of the class of a node.
    fn class(&self, id: MetadataId) -> u32 {
        let mut class = id.raw();
        // Not deep: the class with fewer uses goes below the other one.
        while self.parent[class as usize] != class {
            class = self.parent[class as usize];
        }
        class
    }

    fn representative(&self, id: MetadataId) -> MetadataId {
        MetadataId::from_raw(self.classes[self.class(id) as usize].representative)
    }

    fn close(&mut self) {
        let mut seen: FastHashMap<u64, MetadataId> = FastHashMap::default();
        let mut members: FastHashMap<OdrMember, MetadataId> = FastHashMap::default();
        while let Some(id) = self.queue.pop_front() {
            self.is_queued[id.index()] = false;
            if !self.is_uniqued[id.index()] {
                continue;
            }
            let hash = self.hashes[id.index()];
            // A node that was dropped or whose hash is another one now is
            // replaced.
            if let Some(other) = seen.insert(hash, id)
                && other != id
                && self.is_uniqued[other.index()]
                && self.hashes[other.index()] == hash
                && self.are_equal(id, other)
            {
                self.merge(id, other, false);
                continue;
            }
            if let Some(member) = self.odr_member(id)
                && let Some(other) = members.insert(member, id)
                && other != id
                && self.is_uniqued[other.index()]
                && self.odr_member(other) == Some(member)
            {
                self.merge(id, other, true);
            }
        }
    }

    fn odr_member(&self, id: MetadataId) -> Option<OdrMember> {
        let Metadata::Debug(node) = self.metadata.get(id) else {
            return None;
        };
        odr_member(self.metadata, &node.kind, |id| self.class(id))
    }

    fn are_equal(&self, a: MetadataId, b: MetadataId) -> bool {
        let class = |id: MetadataId| MetadataId::from_raw(self.class(id));
        match (self.metadata.get(a), self.metadata.get(b)) {
            (Metadata::Node { operands: a, .. }, Metadata::Node { operands: b, .. }) => {
                let same = |(a, b): (&MetadataOperand, &MetadataOperand)| {
                    a.child() == b.child() || a.child().map(class) == b.child().map(class)
                };
                a.len() == b.len() && a.iter().zip(b).all(same)
            }
            (Metadata::Debug(a), Metadata::Debug(b)) => {
                a.kind == b.kind
                    || [a, b]
                        .map(|node| {
                            let mut kind = node.kind.clone();
                            clear_ignored_fields(&mut kind);
                            kind.remap_metadata_refs(class);
                            kind
                        })
                        .windows(2)
                        .all(|kinds| kinds[0] == kinds[1])
            }
            (Metadata::Location { location: a, .. }, Metadata::Location { location: b, .. }) => {
                let [mut a, mut b] = [*a, *b];
                a.remap_metadata_refs(class);
                b.remap_metadata_refs(class);
                a == b
            }
            _ => false,
        }
    }

    /// The operands that have to be the same in two nodes that are one, and the
    /// scope, which has to be there in a member before that has an equal one.
    fn key_of(&self, id: MetadataId, as_member: bool) -> (Option<MetadataId>, Vec<MetadataId>) {
        let mut children = Vec::new();
        match self.metadata.get(id) {
            Metadata::Debug(node) if as_member => match node.kind {
                DebugKind::DerivedType { scope, .. } => return (scope, children),
                DebugKind::Subprogram {
                    scope,
                    template_params,
                    ..
                } => {
                    children.extend(template_params);
                    return (scope, children);
                }
                _ => {}
            },
            node => node.push_children(&mut children),
        }
        (None, children)
    }

    /// When each of two nodes gets the last of the operands that make it equal
    /// to the other one. C++ LLVM looks for that one again then. An operand that
    /// is the same in both does not keep them apart, not even if it is defined
    /// later.
    fn completed(&self, nodes: [MetadataId; 2], as_members: bool) -> [usize; 2] {
        let keys = nodes.map(|id| self.key_of(id, as_members));
        let mut last = [0, 1].map(|side| {
            let scope = keys[side].0.map_or(0, |scope| self.settled[scope.index()]);
            self.settled[nodes[side].index()].max(scope)
        });
        for (&a, &b) in keys[0].1.iter().zip(&keys[1].1) {
            if a != b {
                last[0] = last[0].max(self.settled[a.index()]);
                last[1] = last[1].max(self.settled[b.index()]);
            }
        }
        last
    }

    /// Makes two nodes one: the one that was complete first, as it is the one
    /// that C++ LLVM finds when it looks for the other. They can differ if they
    /// are members of a type with an identifier.
    fn merge(&mut self, a: MetadataId, b: MetadataId, as_members: bool) {
        let completed = self.completed([a, b], as_members);
        let defined = [a, b].map(|id| (self.settled[id.index()], id));
        let (keep, drop) = if (completed[0], defined[0]) <= (completed[1], defined[1]) {
            (a, b)
        } else {
            (b, a)
        };
        let replaced = completed[0].max(completed[1]);
        self.settled[drop.index()] = replaced;
        self.is_uniqued[drop.index()] = false;
        self.dropped.push(drop);
        let (into, from) = {
            let (a, b) = (self.class(a), self.class(b));
            if self.classes[a as usize].uses >= self.classes[b as usize].uses {
                (a, b)
            } else {
                (b, a)
            }
        };
        self.parent[from as usize] = into;
        self.classes[into as usize].representative = keep.raw();

        let Class {
            first_use,
            last_use,
            uses,
            ..
        } = self.classes[from as usize];
        let mut next = first_use;
        while next != NONE {
            let Use {
                user,
                next: after,
                weight,
            } = self.uses[next as usize];
            next = after;
            let user = MetadataId::from_raw(user);
            if self.is_uniqued[user.index()] {
                let hash = &mut self.hashes[user.index()];
                *hash = hash
                    .wrapping_sub(operand_hash(weight, from))
                    .wrapping_add(operand_hash(weight, into));
                self.enqueue(user);
            }
        }
        if last_use != NONE {
            let class = &mut self.classes[into as usize];
            self.uses[last_use as usize].next = class.first_use;
            if class.first_use == NONE {
                class.last_use = last_use;
            }
            class.first_use = first_use;
            class.uses += uses;
        }

        // A node that C++ finds to have itself as an operand is distinct.
        let mut refs = Vec::new();
        self.metadata.get(keep).push_children(&mut refs);
        if refs.iter().any(|&child| self.class(child) == into) {
            self.is_uniqued[keep.index()] = false;
            self.self_references.push(keep);
        } else {
            self.enqueue(keep);
        }
    }
}
