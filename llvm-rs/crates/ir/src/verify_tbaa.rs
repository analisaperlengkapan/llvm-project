//! `TBAAVerifier` (`llvm/lib/IR/Verifier.cpp`): the checks of `!tbaa`,
//! `!tbaa.struct` and `llvm.errno.tbaa`, and the removal of invalid `!tbaa`
//! when bitcode is read.
//!
//! C++ keeps one `TBAAVerifier` for a module. So the errors of a type node
//! are reported for the first access tag that reaches it, and a tag that
//! reaches it again fails with no message. [`TbaaChecks`] has the same life.

use llvm_rust_support::{FastHashMap, FastHashSet};

use crate::inst::InstKind;
use crate::module::{Metadata, MetadataId, MetadataOperand, Module};
use crate::node_operands::{NodeOperands, as_integer, as_node, as_string, sign_extend};
use crate::verify::Dump;
use crate::verify_metadata_checks::Failure;

/// Why a tag is not valid: its errors, or none when they are those of a type
/// node, which are reported once.
type Invalid = Vec<Failure>;

/// A type node on the way from a scalar type up to the root.
#[derive(Clone, Copy)]
struct Scalar {
    /// The type above it; itself for the one below the root.
    parent: MetadataId,
    /// A type further up, for `Scalars::ancestor`.
    jump: MetadataId,
    depth: u32,
    /// The widths of the zero offsets from here on: the first, and the next
    /// one that is different.
    widths: (Option<u32>, Option<u32>),
}

/// The scalar type nodes: `isValidScalarTBAANode`.
///
/// Types can form a long chain, and each tag walks the chain from its access
/// type up to the root. A node keeps what such a walk finds out, so a tag
/// costs no more than a few steps.
#[derive(Default)]
struct Scalars(FastHashMap<MetadataId, Option<Scalar>>);

impl Scalars {
    fn get(&mut self, module: &Module, node: MetadataId) -> Option<Scalar> {
        if let Some(known) = self.0.get(&node) {
            return *known;
        }
        let mut path = Vec::new();
        let mut current = node;
        let above = loop {
            match self.0.get(&current) {
                Some(Some(_)) => break Some(current),
                // No scalar, or a cycle that comes back to the path.
                Some(None) => return None,
                None => {}
            }
            self.0.insert(current, None);
            let (parent, width) = scalar_link(module, current)?;
            path.push((current, width));
            if is_root(module, parent) {
                break None;
            }
            current = parent;
        };
        let mut above = above.and_then(|id| Some((id, self.0.get(&id).copied()??)));
        for (id, width) in path.into_iter().rev() {
            let scalar = match above {
                None => Scalar {
                    parent: id,
                    jump: id,
                    depth: 0,
                    widths: (width, None),
                },
                Some((parent, known)) => Scalar {
                    parent,
                    jump: self.jump_for(parent, known),
                    depth: known.depth + 1,
                    widths: match width {
                        None => known.widths,
                        Some(_) if width == known.widths.0 => known.widths,
                        Some(_) => (width, known.widths.0),
                    },
                },
            };
            self.0.insert(id, Some(scalar));
            above = Some((id, scalar));
        }
        above.map(|(_, scalar)| scalar)
    }

    fn known(&self, node: MetadataId) -> Scalar {
        self.0
            .get(&node)
            .copied()
            .flatten()
            .expect("a type above a scalar type is one")
    }

    /// The jump of a node below `parent`. The lengths of the jumps are those
    /// of a skew binary number, so a search takes logarithmic time.
    fn jump_for(&self, parent: MetadataId, scalar: Scalar) -> MetadataId {
        let jump = self.known(scalar.jump);
        let next = self.known(jump.jump);
        if scalar.depth - jump.depth == jump.depth - next.depth {
            jump.jump
        } else {
            parent
        }
    }

    /// Whether `other` is `node` or a type above it. Both are scalar types.
    fn reaches(&self, node: MetadataId, other: MetadataId) -> bool {
        let depth = self.known(other).depth;
        let mut current = node;
        loop {
            let scalar = self.known(current);
            if scalar.depth <= depth {
                return current == other;
            }
            current = if self.known(scalar.jump).depth < depth {
                scalar.parent
            } else {
                scalar.jump
            };
        }
    }
}

/// The parent of a node with the form of a scalar type, and the width of its
/// offset, if it has one.
fn scalar_link(module: &Module, node: MetadataId) -> Option<(MetadataId, Option<u32>)> {
    let operands = NodeOperands::of(module, node)?;
    as_string(module, operands.get(0))?;
    let width = match operands.len() {
        2 => None,
        3 => match as_integer(module, operands.get(2)) {
            Some((width, 0)) => Some(width),
            _ => return None,
        },
        _ => return None,
    };
    Some((as_node(module, operands.get(1))?, width))
}

/// `IsRootTBAANode`.
fn is_root(module: &Module, node: MetadataId) -> bool {
    NodeOperands::of(module, node).is_none_or(|operands| operands.len() < 2)
}

/// `isNewFormatTBAATypeNode`.
fn is_new_format(module: &Module, operands: &NodeOperands<'_>) -> bool {
    operands.len() >= 3 && as_node(module, operands.get(0)).is_some()
}

const NO_ACCESS: &str = "Did not see access type in access path!";

/// The width of a type node in the new format that has no fields.
const NO_WIDTH: u32 = u32::MAX;

/// Where the fields of a struct type node start, and the operands of each.
const fn field_layout(new_format: bool) -> (usize, usize) {
    if new_format { (3, 3) } else { (1, 2) }
}

/// What the verifier knows about the TBAA nodes of a module.
#[derive(Default)]
pub(crate) struct TbaaChecks {
    scalars: Scalars,
    acyclic: FastHashMap<MetadataId, bool>,
    /// `TBAABaseNodes`: the width of the offsets, or `None` if not valid.
    bases: FastHashMap<MetadataId, Option<u32>>,
    /// The scalar type at the end of a valid struct path in the old format,
    /// by the node, offset and width of a point on the path. Tags for the
    /// types of a deep nest share most of their paths.
    path_ends: FastHashMap<(MetadataId, u128, u32), MetadataId>,
    tags: FastHashMap<MetadataId, Result<(), Invalid>>,
    /// By node and by whether the instruction may have an access tag.
    structs: FastHashMap<(MetadataId, bool), Result<(), Invalid>>,
}

impl TbaaChecks {
    /// `visitTBAAMetadata`. `user` is the instruction with the tag; the
    /// module has the tags of `llvm.errno.tbaa`.
    pub(crate) fn visit_tag(
        &mut self,
        module: &Module,
        user: Option<&InstKind>,
        tag: MetadataId,
        failures: &mut Vec<Failure>,
    ) -> bool {
        let result = self.tag(module, user.is_none_or(may_have_tag), tag, failures);
        report(result, failures)
    }

    /// `visitTBAAStructMetadata`.
    pub(crate) fn visit_struct(
        &mut self,
        module: &Module,
        user: &InstKind,
        node: MetadataId,
        failures: &mut Vec<Failure>,
    ) -> bool {
        let key = (node, may_have_tag(user));
        let result = match self.structs.get(&key) {
            Some(known) => known.clone(),
            None => {
                let result = self.check_struct(module, key.1, node, failures);
                self.structs.insert(key, result.clone());
                result
            }
        };
        report(result, failures)
    }

    fn tag(
        &mut self,
        module: &Module,
        allowed: bool,
        tag: MetadataId,
        failures: &mut Vec<Failure>,
    ) -> Result<(), Invalid> {
        let operands = NodeOperands::of(module, tag).ok_or_else(Vec::new)?;
        if operands.is_empty() {
            return fail("TBAA metadata cannot have 0 operands", tag);
        }
        if !allowed {
            let message = "This instruction shall not have a TBAA access tag!";
            return Err(vec![Failure::subject(message)]);
        }
        if let Some(known) = self.tags.get(&tag) {
            return known.clone();
        }
        let result = self.check_tag(module, tag, &operands, failures);
        self.tags.insert(tag, result.clone());
        result
    }

    fn check_tag(
        &mut self,
        module: &Module,
        tag: MetadataId,
        operands: &NodeOperands<'_>,
        failures: &mut Vec<Failure>,
    ) -> Result<(), Invalid> {
        let base = as_node(module, operands.get(0)).filter(|_| operands.len() >= 3);
        let Some(base) = base else {
            return Err(vec![Failure::subject(
                "Old-style TBAA is no longer allowed, use struct-path TBAA instead",
            )]);
        };
        let access = as_node(module, operands.get(1));
        let new_format = access
            .and_then(|access| NodeOperands::of(module, access))
            .is_some_and(|access| is_new_format(module, &access));
        if new_format && !matches!(operands.len(), 4 | 5) {
            return fail("Access tag metadata must have either 4 or 5 operands", tag);
        }
        if !new_format && operands.len() >= 5 {
            let message = "Struct tag metadata must have either 3 or 4 operands";
            return fail(message, tag);
        }
        if new_format && as_integer(module, operands.get(3)).is_none() {
            return fail("Access size field must be a constant", tag);
        }
        let immutable = if new_format { 4 } else { 3 };
        if operands.len() == immutable + 1 {
            match as_integer(module, operands.get(immutable)) {
                None => {
                    let message = "Immutability tag on struct tag metadata must be a constant";
                    return fail(message, tag);
                }
                Some((_, 0 | 1)) => {}
                Some(_) => {
                    return fail(
                        "Immutability part of the struct tag metadata must be either 0 or 1",
                        tag,
                    );
                }
            }
        }
        let Some(access) = access else {
            let failure = Failure::subject_and_node(
                "Malformed struct tag metadata: base and access-type should be non-null and \
                 point to Metadata nodes",
                tag,
            );
            return Err(vec![failure.and(Dump::Metadata(base))]);
        };
        let access_error = if new_format {
            (!self.parents_are_acyclic(module, access))
                .then_some("Cycle detected in access type parent chain")
        } else {
            (self.scalars.get(module, access).is_none())
                .then_some("Access type node must be a valid scalar type")
        };
        if let Some(message) = access_error {
            let failure = Failure::subject_and_node(message, tag);
            return Err(vec![failure.and(Dump::Metadata(access))]);
        }
        let Some(offset) = as_integer(module, operands.get(2)) else {
            return fail("Offset must be constant integer", tag);
        };
        let path = Path {
            tag,
            access,
            new_format,
        };
        self.walk(module, &path, base, offset, failures)
    }

    /// Follows the struct path of a tag from its base type: into the field
    /// at the offset, until a scalar type, and then up to the root.
    fn walk(
        &mut self,
        module: &Module,
        path: &Path,
        base: MetadataId,
        (width, mut offset): (u32, u128),
        failures: &mut Vec<Failure>,
    ) -> Result<(), Invalid> {
        let mut seen_access = false;
        let mut visited = FastHashSet::default();
        let mut passed = Vec::new();
        let mut current = base;
        while !is_root(module, current) {
            // The rest is scalar types, each at offset 0.
            if !path.new_format
                && offset == 0
                && let Some(scalar) = self.scalars.get(module, current)
            {
                let (first, other) = scalar.widths;
                let different = first.filter(|first| *first != width).or(other);
                if let Some(different) = different {
                    return path.width_error(different, width);
                }
                for point in passed {
                    self.path_ends.insert(point, current);
                }
                seen_access = self.scalars.reaches(current, path.access);
                break;
            }
            if !visited.insert(current) {
                return fail("Cycle detected in struct path", path.tag);
            }
            if !path.new_format {
                // No type on the way is the access type, which is a scalar.
                if let Some(end) = self.path_ends.get(&(current, offset, width)) {
                    (current, offset) = (*end, 0);
                    continue;
                }
                passed.push((current, offset, width));
            }
            let Some(base_width) = self.base_width(module, current, path.new_format, failures)
            else {
                return Err(Vec::new());
            };
            seen_access |= current == path.access;
            let is_access = current == path.access || self.scalars.get(module, current).is_some();
            if is_access && offset != 0 {
                let message = "Offset not zero at the point of scalar access";
                let failure = Failure::subject_and_node(message, path.tag);
                return Err(vec![failure.and(signed(width, offset))]);
            }
            let width_ok = base_width == width
                || base_width == 0 && offset == 0
                || path.new_format && base_width == NO_WIDTH;
            if !width_ok {
                return path.width_error(base_width, width);
            }
            if path.new_format && seen_access {
                break;
            }
            let Some((field, within)) = field_at(module, current, offset, path.new_format) else {
                let message = "Could not find TBAA parent in struct type node";
                let failure = Failure::subject_and_node(message, current);
                let end = Failure::subject_and_node(NO_ACCESS, path.tag);
                return Err(vec![failure.and(signed(width, offset)), end]);
            };
            current = field;
            offset = if width < 128 {
                within & ((1 << width) - 1)
            } else {
                within
            };
        }
        if seen_access {
            Ok(())
        } else {
            fail(NO_ACCESS, path.tag)
        }
    }

    /// `verifyTBAABaseNode` for a node that is not the root.
    fn base_width(
        &mut self,
        module: &Module,
        node: MetadataId,
        new_format: bool,
        failures: &mut Vec<Failure>,
    ) -> Option<u32> {
        if let Some(known) = self.bases.get(&node) {
            return *known;
        }
        let width = self.check_base(module, node, new_format, failures);
        self.bases.insert(node, width);
        width
    }

    /// `verifyTBAABaseNodeImpl`.
    fn check_base(
        &mut self,
        module: &Module,
        node: MetadataId,
        new_format: bool,
        failures: &mut Vec<Failure>,
    ) -> Option<u32> {
        let operands = NodeOperands::of(module, node)?;
        if operands.len() == 2 {
            return self.scalars.get(module, node).map(|_| 0);
        }
        if new_format && operands.len() % 3 != 0 {
            failures.push(Failure::node(
                "Access tag nodes must have the number of operands that is a multiple of 3!",
                node,
            ));
            return None;
        }
        if !new_format && operands.len() % 2 != 1 {
            failures.push(Failure::node(
                "Struct tag nodes must have an odd number of operands!",
                node,
            ));
            return None;
        }
        if new_format && as_integer(module, operands.get(1)).is_none() {
            let message = "Type size nodes must be constants!";
            failures.push(Failure::subject_and_node(message, node));
            return None;
        }
        if !new_format && as_string(module, operands.get(0)).is_none() {
            failures.push(Failure::node(
                "Struct tag nodes have a string as their first operand",
                node,
            ));
            return None;
        }
        let mut width = NO_WIDTH;
        let mut previous = None;
        let mut valid = true;
        let mut wrong = |message| {
            failures.push(Failure::subject_and_node(message, node));
            valid = false;
        };
        let (first, step) = field_layout(new_format);
        for index in (first..operands.len()).step_by(step) {
            if as_node(module, operands.get(index)).is_none() {
                wrong("Incorrect field entry in struct type node!");
                continue;
            }
            let Some((bits, offset)) = as_integer(module, operands.get(index + 1)) else {
                wrong("Offset entries must be constants!");
                continue;
            };
            if width == NO_WIDTH {
                width = bits;
            }
            if width != bits {
                wrong("Bitwidth between the offsets and struct type entries must match");
                continue;
            }
            if previous.is_some_and(|previous| previous > offset) {
                wrong("Offsets must be increasing!");
            }
            previous = Some(offset);
            if new_format && as_integer(module, operands.get(index + 2)).is_none() {
                wrong("Member size entries must be constants!");
            }
        }
        valid.then_some(width)
    }

    /// `hasAcyclicTBAAParentChain`.
    fn parents_are_acyclic(&mut self, module: &Module, node: MetadataId) -> bool {
        let mut path = Vec::new();
        let mut current = Some(node);
        let acyclic = loop {
            let Some(node) = current else {
                break true;
            };
            // False for a node on the path, which the chain comes back to.
            if let Some(known) = self.acyclic.get(&node) {
                break *known;
            }
            self.acyclic.insert(node, false);
            path.push(node);
            current = NodeOperands::of(module, node).and_then(|operands| {
                let parent = if is_new_format(module, &operands) {
                    0
                } else {
                    1
                };
                as_node(module, operands.get(parent)).filter(|_| operands.len() >= 2)
            });
        };
        if acyclic {
            for node in path {
                self.acyclic.insert(node, true);
            }
        }
        acyclic
    }

    fn check_struct(
        &mut self,
        module: &Module,
        allowed: bool,
        node: MetadataId,
        failures: &mut Vec<Failure>,
    ) -> Result<(), Invalid> {
        let operands = NodeOperands::of(module, node).ok_or_else(Vec::new)?;
        if operands.len() % 3 != 0 {
            return fail("!tbaa.struct operands must come in groups of three", node);
        }
        let mut previous = None;
        for index in (0..operands.len()).step_by(3) {
            let Some((_, offset)) = as_integer(module, operands.get(index)) else {
                let message = "!tbaa.struct field offset must be a constant integer";
                return fail(message, node);
            };
            if as_integer(module, operands.get(index + 1)).is_none() {
                return fail("!tbaa.struct field size must be a constant integer", node);
            }
            let tag = operands.get(index + 2);
            if tag.is_some() {
                let Some(tag) = as_node(module, tag) else {
                    return fail("!tbaa.struct field tag must be null or an MDNode", node);
                };
                self.tag(module, allowed, tag, failures)?;
            }
            if previous.is_some_and(|previous| previous > offset) {
                return fail("!tbaa.struct field offsets must be non-decreasing", node);
            }
            previous = Some(offset);
        }
        Ok(())
    }
}

/// The tag whose struct path is followed.
struct Path {
    tag: MetadataId,
    access: MetadataId,
    new_format: bool,
}

impl Path {
    fn width_error(&self, base: u32, offset: u32) -> Result<(), Invalid> {
        let message = "Access bit-width not the same as description bit-width";
        let failure = Failure::subject_and_node(message, self.tag);
        let failure = failure.and(Dump::Number(u64::from(base)));
        Err(vec![failure.and(Dump::Number(u64::from(offset)))])
    }
}

/// `getFieldNodeFromTBAABaseNode` for a valid type node: the field at an
/// offset and the offset in it. The offsets do not decrease, so a tag for
/// each field of a wide struct takes no search through all of them.
fn field_at(
    module: &Module,
    node: MetadataId,
    offset: u128,
    new_format: bool,
) -> Option<(MetadataId, u128)> {
    let operands = NodeOperands::of(module, node)?;
    let field = |index: usize| {
        let (_, start) = as_integer(module, operands.get(index + 1))?;
        let field = as_node(module, operands.get(index))?;
        Some((field, offset.wrapping_sub(start)))
    };
    if operands.len() == 2 {
        return Some((as_node(module, operands.get(1))?, offset));
    }
    let (first, step) = field_layout(new_format);
    let count = (operands.len() - first) / step;
    if count == 0 {
        // A type in the new format with no fields: C++ takes its parent, and
        // its size for the offset.
        return field(0);
    }
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        let (_, start) = as_integer(module, operands.get(first + middle * step + 1))?;
        if start > offset {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    field(first + low.checked_sub(1)? * step)
}

/// The instructions that access memory with a type.
fn may_have_tag(kind: &InstKind) -> bool {
    matches!(
        kind,
        InstKind::Load { .. }
            | InstKind::Store { .. }
            | InstKind::Call { .. }
            | InstKind::VaArg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::CmpXchg { .. }
    )
}

fn signed(bits: u32, value: u128) -> Dump {
    Dump::Signed(sign_extend(bits, value))
}

fn fail(message: &'static str, node: MetadataId) -> Result<(), Invalid> {
    Err(vec![Failure::subject_and_node(message, node)])
}

fn report(result: Result<(), Invalid>, failures: &mut Vec<Failure>) -> bool {
    match result {
        Ok(()) => true,
        Err(errors) => {
            failures.extend(errors);
            false
        }
    }
}

/// The `!tbaa` and `!tbaa.struct` of older bitcode, as `MetadataLoader` and
/// `BitcodeReader::materialize` leave them: tags that name only a scalar type
/// get a struct path, a `!tbaa.struct` with decreasing offsets is dropped,
/// and if a `!tbaa` is not valid then, the module loses all of them.
pub fn upgrade_bitcode_tbaa(module: &mut Module) {
    let mut uses = Vec::new();
    for (function_id, function) in module.functions.iter() {
        for inst in function.inst_metadata.ids() {
            for entry in function.inst_metadata.metadata_other_than_dbg(inst) {
                let is_struct = entry.kind == "tbaa.struct";
                if is_struct || entry.kind == "tbaa" {
                    uses.push((function_id, inst, is_struct, entry.node));
                }
            }
        }
    }
    if uses.is_empty() {
        return;
    }
    let mut upgrade = TagUpgrade::default();
    let mut is_changed = false;
    let mut structs: FastHashMap<MetadataId, Option<MetadataId>> = FastHashMap::default();
    for (function, inst, is_struct, old) in uses {
        let new = if !is_struct {
            Some(upgrade.tag(module, old))
        } else if let Some(known) = structs.get(&old) {
            *known
        } else {
            let new = upgrade.tbaa_struct(module, old);
            structs.insert(old, new);
            new
        };
        if new == Some(old) {
            continue;
        }
        is_changed = true;
        let kind = if is_struct { "tbaa.struct" } else { "tbaa" };
        let metadata = &mut module.functions[function].inst_metadata;
        let mut entries = metadata.metadata_other_than_dbg(inst).to_vec();
        entries.retain_mut(|entry| {
            if entry.kind != kind {
                return true;
            }
            entry.node = new.unwrap_or(entry.node);
            new.is_some()
        });
        metadata.set_metadata_other_than_dbg(inst, entries);
    }
    if is_changed {
        module.uniquify_metadata();
    }
    if !tags_are_valid(module) {
        strip_tags(module);
    }
}

/// `UpgradeTBAANode` and `UpgradeTBAAStructNode`, with the tags that have
/// been upgraded.
#[derive(Default)]
struct TagUpgrade(FastHashMap<MetadataId, MetadataId>);

impl TagUpgrade {
    fn tag(&mut self, module: &mut Module, old: MetadataId) -> MetadataId {
        if let Some(new) = self.0.get(&old) {
            return *new;
        }
        let new = upgraded_tag(module, old).unwrap_or(old);
        self.0.insert(old, new);
        new
    }

    /// The upgraded node, or `None` if its offsets decrease.
    fn tbaa_struct(&mut self, module: &mut Module, old: MetadataId) -> Option<MetadataId> {
        let Metadata::Node { operands, .. } = module.metadata(old) else {
            return Some(old);
        };
        if operands.len() % 3 != 0 {
            return Some(old);
        }
        let mut operands = operands.clone();
        let mut previous = None;
        let mut changed = false;
        for field in operands.as_chunks_mut::<3>().0 {
            if let Some((_, offset)) = as_integer(module, field[0].child()) {
                if previous.is_some_and(|previous| previous > offset) {
                    return None;
                }
                previous = Some(offset);
            }
            if let Some(tag) = as_node(module, field[2].child()) {
                let new = self.tag(module, tag);
                if new != tag {
                    field[2] = MetadataOperand::Node(new);
                    changed = true;
                }
            }
        }
        Some(if changed {
            tuple(module, operands)
        } else {
            old
        })
    }
}

/// The struct path of a tag that is only a scalar type, or a scalar type and
/// whether the memory is constant.
fn upgraded_tag(module: &mut Module, old: MetadataId) -> Option<MetadataId> {
    let operands = NodeOperands::of(module, old)?;
    let count = operands.len();
    if count == 0 || count >= 3 && as_node(module, operands.get(0)).is_some() {
        return None;
    }
    // Three operands are a tuple's: no specialized node starts with a string
    // here and is a tag.
    let constant = match module.metadata(old) {
        Metadata::Node { operands, .. } if count == 3 => Some(operands.clone()),
        _ => None,
    };
    let offset_ty = module.types.int(64);
    let zero = module.const_int(offset_ty, 0);
    let zero = module.add_metadata_value(offset_ty, zero);
    let zero = MetadataOperand::Inline(zero);
    let (scalar, constant) = match constant {
        Some(mut operands) => {
            let constant = operands.pop();
            (tuple(module, operands), constant)
        }
        None => (old, None),
    };
    let scalar = MetadataOperand::Node(scalar);
    let mut operands = vec![scalar.clone(), scalar, zero];
    operands.extend(constant);
    Some(tuple(module, operands))
}

fn tuple(module: &mut Module, operands: Vec<MetadataOperand>) -> MetadataId {
    module.add_metadata(Metadata::Node {
        distinct: false,
        operands,
    })
}

fn tags_are_valid(module: &Module) -> bool {
    let mut checks = TbaaChecks::default();
    let mut failures = Vec::new();
    for (_, function) in module.functions.iter() {
        for inst in function.inst_metadata.ids() {
            for entry in function.inst_metadata.metadata_other_than_dbg(inst) {
                let user = Some(&function.insts[inst].kind);
                if entry.kind == "tbaa"
                    && !checks.visit_tag(module, user, entry.node, &mut failures)
                {
                    return false;
                }
            }
        }
    }
    true
}

fn strip_tags(module: &mut Module) {
    for function in module.functions.values_mut() {
        let metadata = &mut function.inst_metadata;
        for inst in metadata.ids() {
            let entries = metadata.metadata_other_than_dbg(inst);
            if entries.iter().any(|entry| entry.kind == "tbaa") {
                let mut entries = entries.to_vec();
                entries.retain(|entry| entry.kind != "tbaa");
                metadata.set_metadata_other_than_dbg(inst, entries);
            }
        }
    }
}
