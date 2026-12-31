//! Sizes and alignments of types: `DataLayout`.
//!
//! A module reads its layout string once, into [`LayoutSpecs`], and measures
//! each type once, after the types it contains ([`TypeLayouts`]). A query
//! therefore costs the same however long the string or deep the type is.

use std::collections::BTreeMap;
use std::sync::PoisonError;

use llvm_rust_support::{ClearForReuse, FastHashMap, FastHashSet};

use crate::module::{Module, layout_addrspace_and_name, layout_integer};
use crate::ty::{Type, TypeId};

const MAX_POINTER_BITS: u64 = (1 << 24) - 1;

/// An ABI and a preferred alignment, in bytes.
type Alignments = (u64, u64);

/// What a data layout string says. Where it repeats a specification, the
/// last one counts.
#[derive(Clone, Debug)]
pub(crate) struct LayoutSpecs {
    pub(crate) program_addrspace: u32,
    pub(crate) alloca_addrspace: u32,
    aggregate: Alignments,
    /// By bit width, with the defaults of the widths the string leaves out.
    integers: BTreeMap<u32, Alignments>,
    floats: FastHashMap<u32, Alignments>,
    vectors: FastHashMap<u64, Alignments>,
    /// `ve`: other vectors align as their elements.
    vectors_align_as_elements: bool,
    /// Size in bits and alignments by address space.
    pointers: FastHashMap<u32, (u64, Alignments)>,
    /// `DataLayout::getAddressSizeInBits` by address space.
    address_bits: FastHashMap<u32, u64>,
}

impl Default for LayoutSpecs {
    fn default() -> Self {
        Self {
            program_addrspace: 0,
            alloca_addrspace: 0,
            aggregate: (1, 8),
            integers: BTreeMap::from([
                (1, (1, 1)),
                (8, (1, 1)),
                (16, (2, 2)),
                (32, (4, 4)),
                (64, (4, 8)),
            ]),
            floats: FastHashMap::default(),
            vectors: FastHashMap::default(),
            vectors_align_as_elements: false,
            pointers: FastHashMap::default(),
            address_bits: FastHashMap::default(),
        }
    }
}

impl LayoutSpecs {
    /// Reads a layout string. What `validate_data_layout` rejects is ignored.
    pub(crate) fn parse(layout: &str) -> Self {
        let mut specs = Self::default();
        for part in layout.split('-') {
            if let Some(addrspace) = part.strip_prefix('P') {
                specs.program_addrspace = addrspace.parse().unwrap_or(0);
            } else if let Some(addrspace) = part.strip_prefix('A') {
                specs.alloca_addrspace = addrspace.parse().unwrap_or(0);
            } else if part == "ve" {
                specs.vectors_align_as_elements = true;
            } else if let Some((name, rest)) = part.split_once(':') {
                match parse_pointer_addrspace(name) {
                    Some(addrspace) => specs.read_pointer(addrspace, rest),
                    None => specs.read_alignment(name, rest),
                }
            }
        }
        specs
    }

    /// `DataLayout::getPointerSizeInBits`.
    pub(crate) fn pointer_size_in_bits(&self, addrspace: u32) -> u64 {
        self.pointers.get(&addrspace).map_or(64, |(size, _)| *size)
    }

    /// `DataLayout::getIndexTypeSizeInBits`.
    pub(crate) fn index_size_in_bits(&self, addrspace: u32) -> u64 {
        self.address_bits
            .get(&addrspace)
            .copied()
            .unwrap_or_else(|| self.pointer_size_in_bits(addrspace))
    }

    /// `p[addrspace]:size:abi[:preferred[:index]]` in bits.
    fn read_pointer(&mut self, addrspace: u32, rest: &str) {
        let mut values = rest.split(':').map(|value| value.parse::<u64>().ok());
        let size = values.next().flatten();
        let abi = values.next().flatten();
        let preferred = values.next().flatten();
        let address_bits = values.next().unwrap_or(size).unwrap_or(64);
        self.address_bits.insert(addrspace, address_bits);
        if let Some(size @ 1..=MAX_POINTER_BITS) = size
            && let Some(abi) = abi
        {
            let abi = (abi / 8).max(1);
            let preferred = preferred.map_or(abi, |bits| (bits / 8).max(1));
            self.pointers.insert(addrspace, (size, (abi, preferred)));
        }
    }

    /// `i`, `f`, `v` or `a`, a size, and `abi[:preferred]` in bits.
    fn read_alignment(&mut self, name: &str, rest: &str) {
        let Some((kind, size)) = name.split_at_checked(1) else {
            return;
        };
        let mut values = rest.split(':').map(|value| value.parse::<u64>().ok());
        let Some(abi) = values.next().flatten() else {
            return;
        };
        let abi = abi / 8;
        let alignments = (abi, values.next().flatten().map_or(abi, |bits| bits / 8));
        if kind == "a" {
            if size.is_empty() || size.parse::<u32>() == Ok(0) {
                self.aggregate = alignments;
            }
            return;
        }
        let Ok(size) = size.parse::<u32>() else {
            return;
        };
        match kind {
            "i" => {
                self.integers.insert(size, alignments);
            }
            "f" => {
                self.floats.insert(size, alignments);
            }
            "v" => {
                self.vectors.insert(u64::from(size), alignments);
            }
            _ => {}
        }
    }

    /// An integer of a width without a specification aligns as the next
    /// wider one that has one, or else as the widest.
    fn integer(&self, bits: u32) -> Alignments {
        self.integers
            .range(bits..)
            .next()
            .or_else(|| self.integers.last_key_value())
            .map_or((1, 1), |(&width, &(abi, preferred))| {
                if width == bits {
                    (abi, preferred)
                } else {
                    (abi.max(1), preferred.max(1))
                }
            })
    }

    fn float(&self, bits: u32) -> Alignments {
        self.floats.get(&bits).copied().unwrap_or_else(|| {
            let natural = natural_alignment(u64::from(bits));
            (natural, natural)
        })
    }

    fn vector(&self, bits: u64, element: Alignments) -> Alignments {
        if let Some(&alignments) = self.vectors.get(&bits) {
            return alignments;
        }
        if self.vectors_align_as_elements {
            return element;
        }
        let natural = natural_alignment(bits);
        (natural, natural)
    }

    /// An address space without a specification has address space 0's.
    fn pointer(&self, addrspace: u32) -> (u64, Alignments) {
        self.pointers
            .get(&addrspace)
            .or_else(|| self.pointers.get(&0))
            .copied()
            .unwrap_or((64, (8, 8)))
    }
}

/// The address space of a pointer specification's first component, `None`
/// for any other specification: `p[<flags>][<number>][(<name>)]`, as
/// `validate_pointer_spec` checks it.
fn parse_pointer_addrspace(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('p')?;
    if rest.is_empty() {
        return Some(0);
    }
    if let Some(addrspace) = layout_integer(rest) {
        return Some(addrspace);
    }
    let rest = rest.trim_start_matches(['e', 'u', 'z', 'o']);
    if rest.is_empty() {
        return Some(0);
    }
    layout_addrspace_and_name(rest)
        .ok()
        .map(|(addrspace, _)| addrspace)
}

fn natural_alignment(bits: u64) -> u64 {
    bits.div_ceil(8).next_power_of_two()
}

/// `alignTo`: sizes wrap at 2^64 in C++.
fn align_to(size: u64, align: u64) -> u64 {
    match size % align.max(1) {
        0 => size,
        over => size.wrapping_add(align - over),
    }
}

/// `DataLayout::getTypeStoreSize` measures arrays and structs in bits, so
/// that size wraps at 2^61 bytes. `getTypeAllocSize` counts bytes.
fn size_through_bits(bytes: u64) -> u64 {
    bytes & (u64::MAX >> 3)
}

/// What the layout says about one type.
#[derive(Clone, Copy, Debug, Default)]
struct TypeLayout {
    /// `Type::isSized`.
    sized: bool,
    /// `Type::isScalableTy`: a scalable vector, or a type that contains one.
    scalable: bool,
    /// Whether every named struct in the type has its body, so that no later
    /// definition changes this.
    complete: bool,
    /// Width in bits, `None` for a type without one or past 2^64.
    bits: Option<u64>,
    store_size: u64,
    alloc_size: u64,
    alignments: Alignments,
}

impl TypeLayout {
    /// A type that is not a sequence of others, whose allocation size is its
    /// store size rounded up to its alignment.
    fn scalar(bits: Option<u64>, alignments: Alignments) -> Self {
        let store_size = bits.map_or(0, |bits| bits.div_ceil(8));
        Self {
            sized: bits.is_some(),
            scalable: false,
            complete: true,
            bits,
            store_size,
            alloc_size: align_to(store_size, alignments.0),
            alignments,
        }
    }

    /// A type without a size.
    fn unsized_type() -> Self {
        Self::scalar(None, (1, 1))
    }
}

/// The layouts of the types measured so far.
#[derive(Debug, Default)]
pub(crate) struct TypeLayouts {
    complete: FastHashMap<TypeId, TypeLayout>,
    /// Types with a struct that has no body yet, for the `TypeTable`
    /// generation they were measured in.
    incomplete: FastHashMap<TypeId, TypeLayout>,
    generation: u64,
}

impl TypeLayouts {
    fn get(&self, ty: TypeId, generation: u64) -> Option<TypeLayout> {
        if let Some(layout) = self.complete.get(&ty) {
            return Some(*layout);
        }
        if self.generation != generation {
            return None;
        }
        self.incomplete.get(&ty).copied()
    }

    fn insert(&mut self, ty: TypeId, layout: TypeLayout) {
        if layout.complete {
            self.complete.insert(ty, layout);
        } else {
            self.incomplete.insert(ty, layout);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetLayout {
    Void,
    Pointer(u32),
    Int(u32),
    Array { elem_bits: u32, len: u64 },
    ScalableVector { elem_bits: u32, len: u64 },
}

impl Module {
    /// Returns the ABI alignment of a type from the module data layout.
    pub fn abi_alignment(&self, ty: TypeId) -> u64 {
        self.type_alignments(ty).0
    }

    /// Returns the preferred alignment of a type from the module data layout.
    pub fn preferred_alignment(&self, ty: TypeId) -> u64 {
        self.type_alignments(ty).1
    }

    /// The ABI and the preferred alignment of a type.
    pub(crate) fn type_alignments(&self, ty: TypeId) -> (u64, u64) {
        match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => self.layout_specs().integer(*bits),
            Type::Float(kind) => self.layout_specs().float(kind.bits()),
            Type::Pointer(addrspace) => self.layout_specs().pointer(*addrspace).1,
            _ => self.type_layout(ty).alignments,
        }
    }

    pub(crate) fn pointer_bits(&self, addrspace: u32) -> u64 {
        self.layout_specs().pointer(addrspace).0
    }

    /// `DataLayout::getAddressSizeInBits`: the index width of the address
    /// space's pointers, or their width when the layout gives none.
    pub(crate) fn address_bits(&self, addrspace: u32) -> u64 {
        let bits = &self.layout_specs().address_bits;
        bits.get(&addrspace)
            .or_else(|| bits.get(&0))
            .copied()
            .unwrap_or(64)
    }

    pub(crate) fn type_bit_width(&self, ty: TypeId) -> Option<u64> {
        // Scalars, nearly every query, do not need the lock.
        match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => Some(u64::from(*bits)),
            Type::Float(kind) => Some(u64::from(kind.bits())),
            Type::Pointer(addrspace) => Some(self.pointer_bits(*addrspace)),
            _ => self.type_layout(ty).bits,
        }
    }

    /// Returns true when a type has a complete by-value layout:
    /// `Type::isSized`.
    pub fn is_sized_type(&self, ty: TypeId) -> bool {
        match self.types.get(ty) {
            Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_) => true,
            _ => self.type_layout(ty).sized,
        }
    }

    /// `Type::isScalableTy`: a scalable vector, or a type that contains one.
    pub fn is_scalable_type(&self, ty: TypeId) -> bool {
        match self.types.get(ty) {
            Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_) => false,
            _ => self.type_layout(ty).scalable,
        }
    }

    /// Returns the allocation size of a type in bytes.
    pub fn type_alloc_size(&self, ty: TypeId) -> u64 {
        self.type_layout(ty).alloc_size
    }

    /// Returns the store size of a type in bytes.
    pub fn type_store_size(&self, ty: TypeId) -> u64 {
        self.type_layout(ty).store_size
    }

    fn type_layout(&self, ty: TypeId) -> TypeLayout {
        if let Some(layout) = self.scalar_layout(ty) {
            return layout;
        }
        let generation = self.types.generation();
        let known = self
            .type_layouts()
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(ty, generation);
        known.unwrap_or_else(|| self.measure_type(ty))
    }

    /// Measures a type and those in it that were not measured before.
    #[cold]
    fn measure_type(&self, ty: TypeId) -> TypeLayout {
        let generation = self.types.generation();
        let mut layouts = self
            .type_layouts()
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if layouts.generation != generation {
            layouts.generation = generation;
            layouts.incomplete.clear_for_reuse();
        }
        // Children first, on an explicit stack: input depth must not grow
        // the Rust stack.
        let mut stack = vec![(ty, false)];
        let mut active = FastHashSet::default();
        while let Some((id, elements_done)) = stack.pop() {
            if elements_done {
                active.remove(&id);
                let layout = self.sequence_layout(id, &layouts, generation);
                layouts.insert(id, layout);
                continue;
            }
            if layouts.get(id, generation).is_some() {
                continue;
            }
            if let Some(layout) = self.scalar_layout(id) {
                layouts.insert(id, layout);
                continue;
            }
            if !active.insert(id) {
                // The parser and the reader reject a struct that contains
                // itself. Here it has no size.
                let layout = TypeLayout {
                    complete: false,
                    ..TypeLayout::unsized_type()
                };
                layouts.insert(id, layout);
                continue;
            }
            stack.push((id, true));
            match self.types.get(id) {
                Type::Array { elem, .. } | Type::Vector { elem, .. } => stack.push((*elem, false)),
                Type::Struct { fields, .. } => {
                    stack.extend(fields.iter().rev().map(|&field| (field, false)));
                }
                _ => {}
            }
        }
        layouts.get(ty, generation).unwrap_or_default()
    }

    /// The layout of a type that contains no others, `None` for the rest.
    fn scalar_layout(&self, ty: TypeId) -> Option<TypeLayout> {
        let specs = self.layout_specs();
        let int = |bits: u32| TypeLayout::scalar(Some(u64::from(bits)), specs.integer(bits));
        let pointer = |addrspace: u32| {
            let (bits, alignments) = specs.pointer(addrspace);
            TypeLayout::scalar(Some(bits), alignments)
        };
        Some(match self.types.get(ty) {
            Type::Array { .. } | Type::Vector { .. } | Type::Struct { .. } => return None,
            Type::Int(bits) | Type::Byte(bits) => int(*bits),
            Type::Float(kind) => {
                TypeLayout::scalar(Some(u64::from(kind.bits())), specs.float(kind.bits()))
            }
            Type::Pointer(addrspace) => pointer(*addrspace),
            Type::X86Mmx => TypeLayout::scalar(Some(64), (1, 1)),
            Type::Target { name, types, ints } => match self.target_layout(name, types, ints) {
                TargetLayout::Void => TypeLayout::unsized_type(),
                TargetLayout::Pointer(addrspace) => pointer(addrspace),
                TargetLayout::Int(bits) => int(bits),
                TargetLayout::Array { elem_bits, len } => {
                    let alignments = specs.integer(elem_bits);
                    let elem_size = u64::from(elem_bits).div_ceil(8);
                    let size = align_to(elem_size, alignments.0).saturating_mul(len);
                    TypeLayout {
                        sized: true,
                        store_size: size,
                        alloc_size: align_to(size, alignments.0),
                        ..TypeLayout::scalar(size.checked_mul(8), alignments)
                    }
                }
                TargetLayout::ScalableVector { elem_bits, len } => {
                    let bits = u64::from(elem_bits).checked_mul(len);
                    let alignments = specs.vector(bits.unwrap_or(0), specs.integer(elem_bits));
                    TypeLayout {
                        sized: true,
                        scalable: true,
                        ..TypeLayout::scalar(bits, alignments)
                    }
                }
            },
            _ => TypeLayout::unsized_type(),
        })
    }

    /// The layout of an array, vector or struct whose elements are measured.
    fn sequence_layout(&self, ty: TypeId, layouts: &TypeLayouts, generation: u64) -> TypeLayout {
        let of = |id: TypeId| layouts.get(id, generation).unwrap_or_default();
        match self.types.get(ty) {
            Type::Array { elem, len } => {
                let elem = of(*elem);
                let alloc_size = elem.alloc_size.wrapping_mul(*len);
                TypeLayout {
                    bits: elem.bits.and_then(|bits| bits.checked_mul(*len)),
                    store_size: size_through_bits(alloc_size),
                    alloc_size,
                    ..elem
                }
            }
            Type::Vector {
                elem,
                len,
                scalable,
            } => {
                let elem = of(*elem);
                let bits = elem.bits.and_then(|bits| bits.checked_mul(u64::from(*len)));
                let alignments = self
                    .layout_specs()
                    .vector(bits.unwrap_or(0), elem.alignments);
                TypeLayout {
                    sized: elem.sized,
                    scalable: *scalable,
                    complete: elem.complete,
                    ..TypeLayout::scalar(bits, alignments)
                }
            }
            Type::Struct {
                fields,
                packed,
                name,
            } => {
                // A struct without a body, whether it never gets one or its
                // definition comes later in the file, has no size.
                let defined = name.is_none() || self.types.is_defined(ty);
                let mut size = 0u64;
                let mut align = 1u64;
                let mut sized = defined && !self.types.is_opaque(ty);
                let mut scalable = false;
                let mut complete = defined;
                // `containsHomogeneousScalableVectorTypes`: the only struct
                // with a scalable element that has a size.
                let mut one_scalable_vector = fields.first().is_some_and(|&first| {
                    matches!(self.types.get(first), Type::Vector { scalable: true, .. })
                });
                for &field in fields {
                    let layout = of(field);
                    if !*packed {
                        align = align.max(layout.alignments.0);
                        size = align_to(size, layout.alignments.0);
                    }
                    size = size.wrapping_add(layout.alloc_size);
                    sized &= layout.sized;
                    scalable |= layout.scalable;
                    complete &= layout.complete;
                    one_scalable_vector &= Some(&field) == fields.first();
                }
                let size = align_to(size, align);
                let store_size = size_through_bits(size);
                let (abi, preferred) = self.layout_specs().aggregate;
                let alignments = (
                    if *packed { 1 } else { abi.max(align) },
                    preferred.max(align),
                );
                TypeLayout {
                    sized: one_scalable_vector || sized && !scalable,
                    scalable,
                    complete,
                    bits: store_size.checked_mul(8),
                    store_size,
                    alloc_size: align_to(size, alignments.0),
                    alignments,
                }
            }
            _ => TypeLayout::unsized_type(),
        }
    }

    fn target_layout(&self, name: &str, types: &[TypeId], ints: &[u32]) -> TargetLayout {
        match name {
            "spirv.Image" | "spirv.SignedImage" => TargetLayout::Pointer(0),
            "spirv.IntegralConstant" | "spirv.Literal" => TargetLayout::Void,
            "spirv.Type" => {
                let size = ints.get(1).copied().unwrap_or(0);
                let alignment = ints.get(2).copied().unwrap_or(0);
                if size > 0 && alignment > 0 {
                    TargetLayout::Array {
                        elem_bits: alignment,
                        len: u64::from(size) * 8 / u64::from(alignment),
                    }
                } else {
                    TargetLayout::Int(32)
                }
            }
            "spirv.Padding" | "dx.Padding" => TargetLayout::Array {
                elem_bits: 8,
                len: u64::from(ints.first().copied().unwrap_or(0)),
            },
            "amdgpu.stridemark" => TargetLayout::Void,
            _ if name.starts_with("spirv.") => TargetLayout::Pointer(0),
            "llvm.test.vectorelement" => TargetLayout::Int(32),
            _ if name.starts_with("dx.") => TargetLayout::Pointer(0),
            "wasm.funcref" | "wasm.externref" => TargetLayout::Pointer(0),
            "aarch64.svcount" => TargetLayout::ScalableVector {
                elem_bits: 1,
                len: 16,
            },
            "riscv.vector.tuple" => {
                let min_len = types
                    .first()
                    .and_then(|ty| match self.types.get(*ty) {
                        Type::Vector {
                            len,
                            scalable: true,
                            ..
                        } => Some(u64::from(*len)),
                        _ => None,
                    })
                    .unwrap_or(1);
                TargetLayout::ScalableVector {
                    elem_bits: 8,
                    len: min_len.max(8) * u64::from(ints.first().copied().unwrap_or(1)),
                }
            }
            "amdgcn.named.barrier" => TargetLayout::Int(8),
            _ => TargetLayout::Void,
        }
    }
}
