//! LLVM types and the interning table.
//!
//! Types are interned so equality is a `u32` comparison. Named structs are
//! interned by name, which permits forward references such as `%node` used
//! before `%node = type { ... }`.

use core::fmt;
use core::fmt::Write as _;
use llvm_rust_support::FastHashMap;
use std::sync::Arc;

use crate::names::write_name;

/// Handle to an interned type.
pub type TypeId = u32;

/// Sentinel for a value whose type has not been resolved yet.
pub const INVALID_TYPE: TypeId = u32::MAX;

/// Floating-point kinds that textual LLVM IR can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatKind {
    Half,
    BFloat,
    Float,
    Double,
    Fp128,
    X86Fp80,
    PpcFp128,
}

impl FloatKind {
    /// Returns the textual spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Half => "half",
            Self::BFloat => "bfloat",
            Self::Float => "float",
            Self::Double => "double",
            Self::Fp128 => "fp128",
            Self::X86Fp80 => "x86_fp80",
            Self::PpcFp128 => "ppc_fp128",
        }
    }

    /// Returns the storage width in bits.
    pub const fn bits(self) -> u32 {
        match self {
            Self::Half => 16,
            Self::BFloat => 16,
            Self::Float => 32,
            Self::Double => 64,
            Self::Fp128 | Self::PpcFp128 => 128,
            Self::X86Fp80 => 80,
        }
    }
}

/// One LLVM type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Void,
    Label,
    Token,
    Metadata,
    X86Mmx,
    Opaque,
    Int(u32),
    Byte(u32),
    Float(FloatKind),
    Pointer(u32),
    Array {
        elem: TypeId,
        len: u64,
    },
    Vector {
        elem: TypeId,
        len: u32,
        scalable: bool,
    },
    Struct {
        fields: Vec<TypeId>,
        packed: bool,
        name: Option<Arc<str>>,
    },
    Target {
        name: Arc<str>,
        types: Vec<TypeId>,
        ints: Vec<u32>,
    },
    Function {
        ret: TypeId,
        params: Vec<TypeId>,
        varargs: bool,
    },
}

impl Type {
    /// Returns true for the `void` type.
    pub const fn is_void(&self) -> bool {
        matches!(self, Self::Void)
    }

    /// Returns the integer width when this is an integer or byte type.
    pub const fn int_bits(&self) -> Option<u32> {
        match self {
            Self::Int(bits) | Self::Byte(bits) => Some(*bits),
            _ => None,
        }
    }

    /// Returns true for integer and byte scalar types.
    pub const fn is_integer(&self) -> bool {
        matches!(self, Self::Int(_) | Self::Byte(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TypeKey {
    Void,
    Label,
    Token,
    Metadata,
    X86Mmx,
    Opaque,
    Int(u32),
    Byte(u32),
    Float(FloatKind),
    Pointer(u32),
    Array(TypeId, u64),
    Vector(TypeId, u32, bool),
    Struct(Vec<TypeId>, bool),
    Named(Arc<str>),
    Target(Arc<str>, Vec<TypeId>, Vec<u32>),
    Function(TypeId, Vec<TypeId>, bool),
}

impl TypeKey {
    fn from_type(ty: &Type) -> Self {
        match ty {
            Type::Void => Self::Void,
            Type::Label => Self::Label,
            Type::Token => Self::Token,
            Type::Metadata => Self::Metadata,
            Type::X86Mmx => Self::X86Mmx,
            Type::Opaque => Self::Opaque,
            Type::Int(bits) => Self::Int(*bits),
            Type::Byte(bits) => Self::Byte(*bits),
            Type::Float(kind) => Self::Float(*kind),
            Type::Pointer(addrspace) => Self::Pointer(*addrspace),
            Type::Array { elem, len } => Self::Array(*elem, *len),
            Type::Vector {
                elem,
                len,
                scalable,
            } => Self::Vector(*elem, *len, *scalable),
            Type::Struct {
                name: Some(name), ..
            } => Self::Named(Arc::clone(name)),
            Type::Struct {
                fields,
                packed,
                name: None,
            } => Self::Struct(fields.clone(), *packed),
            Type::Target { name, types, ints } => {
                Self::Target(Arc::clone(name), types.clone(), ints.clone())
            }
            Type::Function {
                ret,
                params,
                varargs,
            } => Self::Function(*ret, params.clone(), *varargs),
        }
    }
}

/// Interned type storage.
#[derive(Debug)]
pub struct TypeTable {
    types: Vec<Type>,
    defined: Vec<bool>,
    opaque: Vec<bool>,
    map: FastHashMap<TypeKey, TypeId>,
    named: FastHashMap<Arc<str>, TypeId>,
    int_cache: Vec<Option<TypeId>>,
    byte_cache: Vec<Option<TypeId>>,
    float_cache: [Option<TypeId>; 7],
    simple_cache: [Option<TypeId>; 7],
    last_function: Option<(TypeId, Vec<TypeId>, bool, TypeId)>,
    last_array: Option<(TypeId, u64, TypeId)>,
    last_vector: Option<(TypeId, u32, bool, TypeId)>,
    generation: u64,
}

impl Default for TypeTable {
    fn default() -> Self {
        Self {
            types: Vec::new(),
            defined: Vec::new(),
            opaque: Vec::new(),
            map: FastHashMap::default(),
            named: FastHashMap::default(),
            int_cache: vec![None; 129],
            byte_cache: vec![None; 129],
            float_cache: [None; 7],
            simple_cache: [None; 7],
            last_function: None,
            last_array: None,
            last_vector: None,
            generation: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum PrimitiveSlot {
    Simple(usize),
    Int(usize),
    Byte(usize),
    Float(usize),
}

fn primitive_slot(ty: &Type) -> Option<PrimitiveSlot> {
    match ty {
        Type::Void => Some(PrimitiveSlot::Simple(0)),
        Type::Label => Some(PrimitiveSlot::Simple(1)),
        Type::Token => Some(PrimitiveSlot::Simple(2)),
        Type::Metadata => Some(PrimitiveSlot::Simple(3)),
        Type::X86Mmx => Some(PrimitiveSlot::Simple(4)),
        Type::Opaque => Some(PrimitiveSlot::Simple(5)),
        Type::Pointer(0) => Some(PrimitiveSlot::Simple(6)),
        Type::Pointer(_) => None,
        Type::Int(bits) if (*bits as usize) < 129 => Some(PrimitiveSlot::Int(*bits as usize)),
        Type::Byte(bits) if (*bits as usize) < 129 => Some(PrimitiveSlot::Byte(*bits as usize)),
        Type::Float(kind) => Some(PrimitiveSlot::Float(float_index(*kind))),
        _ => None,
    }
}

/// Internal name prefix for identified structs that have no source name.
///
/// NUL is rejected in textual names, so this cannot collide with a user-written
/// type name. `Module::assign_numeric_type_names` replaces the prefix with the
/// final `%N` spelling.
pub const UNNAMED_TYPE_PREFIX: &str = "\0unnamed_type_";

impl TypeTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns a type.
    ///
    /// A struct with a name is keyed by that name. Use [`Self::define_named`]
    /// to attach the field list.
    pub fn intern(&mut self, ty: Type) -> TypeId {
        let slot = primitive_slot(&ty);
        if let Some(id) = slot.and_then(|slot| self.cached_primitive(slot)) {
            return id;
        }
        let named = match &ty {
            Type::Struct {
                name: Some(name), ..
            } => Some(Arc::clone(name)),
            _ => None,
        };
        let key = TypeKey::from_type(&ty);
        if let Some(&id) = self.map.get(&key) {
            if let Some(slot) = slot {
                self.cache_primitive(slot, id);
            }
            return id;
        }
        let defined = !matches!(&ty, Type::Struct { name: Some(_), .. });
        let id = u32::try_from(self.types.len()).expect("too many types");
        self.types.push(ty);
        self.defined.push(defined);
        self.opaque.push(false);
        self.map.insert(key, id);
        if let Some(name) = named {
            self.named.insert(name, id);
        }
        if let Some(slot) = slot {
            self.cache_primitive(slot, id);
        }
        id
    }

    fn cached_primitive(&self, slot: PrimitiveSlot) -> Option<TypeId> {
        match slot {
            PrimitiveSlot::Simple(index) => self.simple_cache[index],
            PrimitiveSlot::Int(bits) => self.int_cache[bits],
            PrimitiveSlot::Byte(bits) => self.byte_cache[bits],
            PrimitiveSlot::Float(index) => self.float_cache[index],
        }
    }

    fn cache_primitive(&mut self, slot: PrimitiveSlot, id: TypeId) {
        match slot {
            PrimitiveSlot::Simple(index) => self.simple_cache[index] = Some(id),
            PrimitiveSlot::Int(bits) => self.int_cache[bits] = Some(id),
            PrimitiveSlot::Byte(bits) => self.byte_cache[bits] = Some(id),
            PrimitiveSlot::Float(index) => self.float_cache[index] = Some(id),
        }
    }

    /// Returns the handle for a named struct, creating a placeholder if needed.
    pub fn named(&mut self, name: &str) -> TypeId {
        if let Some(&id) = self.named.get(name) {
            return id;
        }
        let stored: Arc<str> = Arc::from(name);
        let id = u32::try_from(self.types.len()).expect("too many types");
        self.types.push(Type::Struct {
            fields: Vec::new(),
            packed: false,
            name: Some(Arc::clone(&stored)),
        });
        self.defined.push(false);
        self.opaque.push(false);
        self.map.insert(TypeKey::Named(Arc::clone(&stored)), id);
        self.named.insert(stored, id);
        id
    }

    /// Marks a named struct as an opaque definition.
    pub fn define_named_opaque(&mut self, name: &str) -> TypeId {
        let id = self.named(name);
        self.defined[id as usize] = true;
        self.opaque[id as usize] = true;
        self.generation = self.generation.wrapping_add(1);
        id
    }

    /// Defines the body of a named struct.
    pub fn define_named(
        &mut self,
        name: &str,
        fields: Vec<TypeId>,
        packed: bool,
    ) -> Result<TypeId, String> {
        let id = self.named(name);
        if self.defined[id as usize] {
            return Err(format!("redefinition of type %{name}"));
        }
        self.types[id as usize] = Type::Struct {
            fields,
            packed,
            name: Some(Arc::from(name)),
        };
        self.defined[id as usize] = true;
        self.opaque[id as usize] = false;
        self.generation = self.generation.wrapping_add(1);
        Ok(id)
    }

    /// Returns the type at `id`.
    #[inline]
    pub fn get(&self, id: TypeId) -> &Type {
        &self.types[id as usize]
    }

    /// Returns true when `id` names an interned type.
    pub fn is_valid(&self, id: TypeId) -> bool {
        (id as usize) < self.types.len()
    }

    /// Returns true when a named struct has a body.
    pub fn is_defined(&self, id: TypeId) -> bool {
        self.defined[id as usize]
    }

    /// Returns true when a named type was defined as opaque.
    pub fn is_opaque(&self, id: TypeId) -> bool {
        self.opaque[id as usize]
    }

    /// A counter that changes when a named type gains a body.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns true when the type is a named struct.
    pub fn is_named(&self, id: TypeId) -> bool {
        matches!(self.types[id as usize], Type::Struct { name: Some(_), .. })
    }

    /// Renames an identified struct, updating both lookup maps.
    pub fn rename_named(&mut self, id: TypeId, name: &str) {
        let Some(old) = self.name(id).map(Arc::from) else {
            return;
        };
        if self.named.get(&old).copied() == Some(id) {
            self.named.remove(&old);
        }
        self.map.remove(&TypeKey::Named(Arc::clone(&old)));
        let new: Arc<str> = Arc::from(name);
        if let Type::Struct { name: stored, .. } = &mut self.types[id as usize] {
            *stored = Some(Arc::clone(&new));
        }
        self.map.insert(TypeKey::Named(Arc::clone(&new)), id);
        self.named.insert(new, id);
    }

    /// Returns the name of a named struct.
    pub fn name(&self, id: TypeId) -> Option<&str> {
        match &self.types[id as usize] {
            Type::Struct {
                name: Some(name), ..
            } => Some(name),
            _ => None,
        }
    }

    /// Returns the struct fields and packed flag.
    pub fn struct_body(&self, id: TypeId) -> Option<(&[TypeId], bool)> {
        match &self.types[id as usize] {
            Type::Struct { fields, packed, .. } => Some((fields, *packed)),
            _ => None,
        }
    }

    /// Resolves the type reached by indexing an aggregate.
    pub fn aggregate_indexed(&self, mut ty: TypeId, indices: &[u32]) -> Option<TypeId> {
        if indices.is_empty() {
            return None;
        }
        for &index in indices {
            ty = match self.get(ty) {
                Type::Array { elem, len } if u64::from(index) < *len => *elem,
                Type::Struct { fields, .. } => *fields.get(index as usize)?,
                _ => return None,
            };
        }
        Some(ty)
    }

    /// Returns the element type, length, and scalability of a vector.
    pub fn vector_info(&self, ty: TypeId) -> Option<(TypeId, u32, bool)> {
        match self.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => Some((*elem, *len, *scalable)),
            _ => None,
        }
    }

    /// Returns the element type of a vector.
    pub fn vector_element(&self, ty: TypeId) -> Option<TypeId> {
        self.vector_info(ty).map(|(elem, _, _)| elem)
    }

    /// Returns the number of interned types.
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// Returns true when no types are interned.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// Returns the interned handle for a structurally equal type.
    pub fn find(&self, ty: &Type) -> Option<TypeId> {
        self.map.get(&TypeKey::from_type(ty)).copied()
    }

    /// Returns a lower bound on the length and the nesting depth of each
    /// type's printed spelling. Callers use them to skip printing types that
    /// cannot match a query. Both are computed from children once, so nested
    /// aliases cost linear work instead of reprinting every prefix.
    pub fn text_metrics(&self) -> (Vec<usize>, Vec<usize>) {
        fn digits(mut value: u64) -> usize {
            let mut count = 1;
            while value >= 10 {
                value /= 10;
                count += 1;
            }
            count
        }
        fn depth(table: &TypeTable, id: TypeId, depths: &[usize]) -> usize {
            let child = |id: TypeId| depths[id as usize];
            match table.get(id) {
                Type::Pointer(0) => 0,
                Type::Pointer(_) => 1,
                Type::Array { elem, .. } | Type::Vector { elem, .. } => 1 + child(*elem),
                Type::Struct { name: Some(_), .. } => 0,
                Type::Struct {
                    fields, name: None, ..
                } => 1 + fields.iter().map(|field| child(*field)).max().unwrap_or(0),
                Type::Target { types, .. } => {
                    1 + types.iter().map(|ty| child(*ty)).max().unwrap_or(0)
                }
                Type::Function { ret, params, .. } => {
                    1 + core::iter::once(ret)
                        .chain(params)
                        .map(|ty| child(*ty))
                        .max()
                        .unwrap_or(0)
                }
                _ => 0,
            }
        }

        fn lower(table: &TypeTable, id: TypeId, lengths: &[usize]) -> usize {
            let child = |id: TypeId| lengths[id as usize].max(1);
            match table.get(id) {
                Type::Void => 4,
                Type::Label | Type::Token => 5,
                Type::Metadata => 8,
                Type::X86Mmx => 7,
                Type::Opaque => 6,
                Type::Int(bits) => 1 + digits(u64::from(*bits)),
                Type::Byte(bits) => 1 + digits(u64::from(*bits)),
                Type::Float(kind) => kind.as_str().len(),
                Type::Pointer(0) => 3,
                Type::Pointer(addrspace) => 14 + digits(u64::from(*addrspace)),
                Type::Array { elem, len } => 5 + digits(*len) + child(*elem),
                Type::Vector {
                    elem,
                    len,
                    scalable,
                } => 5 + digits(u64::from(*len)) + child(*elem) + if *scalable { 9 } else { 0 },
                Type::Struct {
                    name: Some(name), ..
                } => 1 + name.len(),
                Type::Struct {
                    fields,
                    packed,
                    name: None,
                } => {
                    if fields.is_empty() {
                        if *packed { 4 } else { 2 }
                    } else {
                        fields.iter().map(|field| child(*field)).sum::<usize>() + 2
                    }
                }
                Type::Target { name, types, ints } => {
                    8 + name.len()
                        + types.iter().map(|ty| child(*ty)).sum::<usize>()
                        + ints
                            .iter()
                            .map(|value| digits(u64::from(*value)))
                            .sum::<usize>()
                }
                Type::Function {
                    ret,
                    params,
                    varargs,
                } => {
                    child(*ret)
                        + 2
                        + params.iter().map(|param| child(*param)).sum::<usize>()
                        + if *varargs { 3 } else { 0 }
                }
            }
        }

        let mut lengths = vec![0; self.types.len()];
        let mut depths = vec![0; self.types.len()];
        let mut state = vec![0u8; self.types.len()];
        for root in 0..self.types.len() {
            if state[root] != 0 {
                continue;
            }
            let mut stack = vec![(root as TypeId, false)];
            while let Some((id, expanded)) = stack.pop() {
                if expanded {
                    if state[id as usize] != 2 {
                        lengths[id as usize] = lower(self, id, &lengths);
                        depths[id as usize] = depth(self, id, &depths);
                        state[id as usize] = 2;
                    }
                    continue;
                }
                if state[id as usize] != 0 {
                    continue;
                }
                state[id as usize] = 1;
                stack.push((id, true));
                match self.get(id) {
                    Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                        if state[*elem as usize] == 0 {
                            stack.push((*elem, false));
                        }
                    }
                    Type::Struct {
                        fields, name: None, ..
                    } => {
                        for field in fields {
                            if state[*field as usize] == 0 {
                                stack.push((*field, false));
                            }
                        }
                    }
                    Type::Target { types, .. } => {
                        for ty in types {
                            if state[*ty as usize] == 0 {
                                stack.push((*ty, false));
                            }
                        }
                    }
                    Type::Function { ret, params, .. } => {
                        for ty in core::iter::once(ret).chain(params) {
                            if state[*ty as usize] == 0 {
                                stack.push((*ty, false));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        (lengths, depths)
    }

    /// Iterates over all types and their handles.
    /// C++ `StructType::checkBody` rejects a named struct whose body
    /// reaches the struct itself, as the body is set. Given the named
    /// structs in the order their bodies were defined, returns the index of
    /// the first one whose definition closed a cycle.
    ///
    /// Checking each body as it is defined walks its whole subtree, which is
    /// quadratic for a chain of structs. This finds the same struct with one
    /// linear walk when there is no cycle, and a binary search over the
    /// definitions, each step one walk, when there is.
    pub fn first_recursive_definition(&self, definitions: &[TypeId]) -> Option<usize> {
        let mut rank = vec![u32::MAX; self.types.len()];
        for (index, &id) in definitions.iter().enumerate() {
            if let Some(slot) = rank.get_mut(id as usize) {
                *slot = index as u32;
            }
        }
        let last = definitions.len().checked_sub(1)?;
        if !self.has_cycle_through_definitions(&rank, last as u32) {
            return None;
        }
        let (mut low, mut high) = (0, last);
        while low < high {
            let mid = low + (high - low) / 2;
            if self.has_cycle_through_definitions(&rank, mid as u32) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        Some(low)
    }

    /// Whether the types reach a cycle when only the named structs of rank
    /// at most `limit` have their bodies.
    fn has_cycle_through_definitions(&self, rank: &[u32], limit: u32) -> bool {
        const UNSEEN: u8 = 0;
        const ON_STACK: u8 = 1;
        const DONE: u8 = 2;
        let child = |ty: TypeId, index: usize| -> Option<TypeId> {
            match &self.types[ty as usize] {
                Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                    (index == 0).then_some(*elem)
                }
                Type::Struct { fields, name, .. } => {
                    if name.is_some() && rank[ty as usize] > limit {
                        None
                    } else {
                        fields.get(index).copied()
                    }
                }
                Type::Function { ret, params, .. } => {
                    if index == 0 {
                        Some(*ret)
                    } else {
                        params.get(index - 1).copied()
                    }
                }
                Type::Target { types, .. } => types.get(index).copied(),
                _ => None,
            }
        };
        let mut state = vec![UNSEEN; self.types.len()];
        let mut stack: Vec<(TypeId, usize)> = Vec::new();
        for root in 0..self.types.len() as TypeId {
            if state[root as usize] != UNSEEN {
                continue;
            }
            state[root as usize] = ON_STACK;
            stack.push((root, 0));
            while let Some(frame) = stack.last_mut() {
                let (ty, next) = *frame;
                match child(ty, next) {
                    Some(field) => {
                        frame.1 += 1;
                        match state.get(field as usize) {
                            Some(&UNSEEN) => {
                                state[field as usize] = ON_STACK;
                                stack.push((field, 0));
                            }
                            Some(&ON_STACK) => return true,
                            _ => {}
                        }
                    }
                    None => {
                        state[ty as usize] = DONE;
                        stack.pop();
                    }
                }
            }
        }
        false
    }

    pub fn iter(&self) -> impl Iterator<Item = (TypeId, &Type)> {
        self.types
            .iter()
            .enumerate()
            .map(|(id, ty)| (id as TypeId, ty))
    }

    /// Returns a display wrapper that resolves nested type handles.
    pub fn display(&self, id: TypeId) -> TypeDisplay<'_> {
        TypeDisplay {
            table: self,
            id,
            limit: usize::MAX,
        }
    }

    /// Returns a display wrapper that stops after `limit` bytes.
    pub fn display_bounded(&self, id: TypeId, limit: usize) -> TypeDisplay<'_> {
        TypeDisplay {
            table: self,
            id,
            limit,
        }
    }

    /// Convenience constructors.
    pub fn void(&mut self) -> TypeId {
        if let Some(id) = self.simple_cache[0] {
            return id;
        }
        self.intern(Type::Void)
    }

    /// Returns `token`.
    pub fn x86_mmx(&mut self) -> TypeId {
        if let Some(id) = self.simple_cache[4] {
            return id;
        }
        self.intern(Type::X86Mmx)
    }

    pub fn token(&mut self) -> TypeId {
        if let Some(id) = self.simple_cache[2] {
            return id;
        }
        self.intern(Type::Token)
    }

    /// Returns `iN`.
    #[inline]
    pub fn int(&mut self, bits: u32) -> TypeId {
        if let Some(id) = self.int_cache.get(bits as usize).copied().flatten() {
            return id;
        }
        self.intern(Type::Int(bits))
    }

    /// Returns `bN`.
    #[inline]
    pub fn byte(&mut self, bits: u32) -> TypeId {
        if let Some(id) = self.byte_cache.get(bits as usize).copied().flatten() {
            return id;
        }
        self.intern(Type::Byte(bits))
    }

    /// Returns a floating-point type.
    #[inline]
    pub fn float(&mut self, kind: FloatKind) -> TypeId {
        if let Some(id) = self.float_cache[float_index(kind)] {
            return id;
        }
        self.intern(Type::Float(kind))
    }

    /// Returns `ptr`.
    #[inline]
    pub fn pointer(&mut self) -> TypeId {
        if let Some(id) = self.simple_cache[5] {
            return id;
        }
        self.intern(Type::Pointer(0))
    }

    /// Returns `ptr addrspace(n)`.
    pub fn pointer_in(&mut self, addrspace: u32) -> TypeId {
        if addrspace == 0 {
            return self.pointer();
        }
        self.intern(Type::Pointer(addrspace))
    }

    /// Returns an array type.
    #[inline]
    pub fn array(&mut self, elem: TypeId, len: u64) -> TypeId {
        if let Some((cached_elem, cached_len, id)) = self.last_array
            && cached_elem == elem
            && cached_len == len
        {
            return id;
        }
        let id = self.intern(Type::Array { elem, len });
        self.last_array = Some((elem, len, id));
        id
    }

    /// Returns a vector type.
    #[inline]
    pub fn vector(&mut self, elem: TypeId, len: u32, scalable: bool) -> TypeId {
        if let Some((cached_elem, cached_len, cached_scalable, id)) = self.last_vector
            && cached_elem == elem
            && cached_len == len
            && cached_scalable == scalable
        {
            return id;
        }
        let id = self.intern(Type::Vector {
            elem,
            len,
            scalable,
        });
        self.last_vector = Some((elem, len, scalable, id));
        id
    }

    /// Returns a function type.
    pub fn function(&mut self, ret: TypeId, params: Vec<TypeId>, varargs: bool) -> TypeId {
        if let Some((cached_ret, cached_params, cached_varargs, id)) = &self.last_function
            && *cached_ret == ret
            && *cached_varargs == varargs
            && cached_params.as_slice() == params.as_slice()
        {
            return *id;
        }
        let stored = params.clone();
        let id = self.intern(Type::Function {
            ret,
            params,
            varargs,
        });
        self.last_function = Some((ret, stored, varargs, id));
        id
    }
}

fn float_index(kind: FloatKind) -> usize {
    match kind {
        FloatKind::Half => 0,
        FloatKind::BFloat => 1,
        FloatKind::Float => 2,
        FloatKind::Double => 3,
        FloatKind::Fp128 => 4,
        FloatKind::X86Fp80 => 5,
        FloatKind::PpcFp128 => 6,
    }
}

/// One step of [`write_type`]'s walk: a type still to print, or text that
/// follows one.
#[derive(Clone, Copy)]
enum TypeTextItem {
    Type(TypeId),
    Text(&'static str),
    U64(u64),
}

std::thread_local! {
    /// [`write_type`]'s stack, kept between calls: printing a module writes
    /// a type for nearly every operand, and an allocation each time would
    /// cost more than the walk.
    static TYPE_TEXT_STACK: core::cell::RefCell<Vec<TypeTextItem>> =
        const { core::cell::RefCell::new(Vec::new()) };
}

/// Writes the spelling of a type that has no element types: everything but
/// arrays, vectors, target types, literal structs and function types.
/// Returns false, writing nothing, for those.
#[inline]
fn write_leaf_type(out: &mut String, ty: &Type) -> bool {
    const INT_NAMES: [&str; 129] = [
        "i0", "i1", "i2", "i3", "i4", "i5", "i6", "i7", "i8", "i9", "i10", "i11", "i12", "i13",
        "i14", "i15", "i16", "i17", "i18", "i19", "i20", "i21", "i22", "i23", "i24", "i25", "i26",
        "i27", "i28", "i29", "i30", "i31", "i32", "i33", "i34", "i35", "i36", "i37", "i38", "i39",
        "i40", "i41", "i42", "i43", "i44", "i45", "i46", "i47", "i48", "i49", "i50", "i51", "i52",
        "i53", "i54", "i55", "i56", "i57", "i58", "i59", "i60", "i61", "i62", "i63", "i64", "i65",
        "i66", "i67", "i68", "i69", "i70", "i71", "i72", "i73", "i74", "i75", "i76", "i77", "i78",
        "i79", "i80", "i81", "i82", "i83", "i84", "i85", "i86", "i87", "i88", "i89", "i90", "i91",
        "i92", "i93", "i94", "i95", "i96", "i97", "i98", "i99", "i100", "i101", "i102", "i103",
        "i104", "i105", "i106", "i107", "i108", "i109", "i110", "i111", "i112", "i113", "i114",
        "i115", "i116", "i117", "i118", "i119", "i120", "i121", "i122", "i123", "i124", "i125",
        "i126", "i127", "i128",
    ];
    match ty {
        Type::Void => out.push_str("void"),
        Type::Label => out.push_str("label"),
        Type::Token => out.push_str("token"),
        Type::X86Mmx => out.push_str("x86_mmx"),
        Type::Metadata => out.push_str("metadata"),
        Type::Opaque => out.push_str("opaque"),
        Type::Int(bits) if (*bits as usize) < INT_NAMES.len() => {
            out.push_str(INT_NAMES[*bits as usize]);
        }
        Type::Int(bits) => {
            out.push('i');
            write_u64(out, u64::from(*bits));
        }
        Type::Byte(bits) => {
            out.push('b');
            write_u64(out, u64::from(*bits));
        }
        Type::Float(kind) => out.push_str(kind.as_str()),
        Type::Pointer(0) => out.push_str("ptr"),
        Type::Pointer(addrspace) => {
            out.push_str("ptr addrspace(");
            write_u64(out, u64::from(*addrspace));
            out.push(')');
        }
        Type::Struct {
            name: Some(name), ..
        } => {
            out.push('%');
            let _ = write_name(out, name);
        }
        Type::Array { .. }
        | Type::Vector { .. }
        | Type::Target { .. }
        | Type::Struct { name: None, .. }
        | Type::Function { .. } => return false,
    }
    true
}

/// Writes a type directly into `out`, bypassing `core::fmt`.
///
/// Printing is on the hot path for `llvm-dis`; the `Display` implementation
/// stays for diagnostics, but the printer uses this to avoid format machinery
/// for the common scalar cases.
pub fn write_type(out: &mut String, table: &TypeTable, id: TypeId) {
    write_type_at_depth(out, table, id, 0);
}

/// How deep [`write_type`] recurses before it continues on an explicit
/// stack. Real types nest a few levels; recursion keeps them at one
/// dispatch per type, and the stack keeps a deep input from overflowing
/// the call stack.
const TYPE_TEXT_RECURSION_LIMIT: u32 = 64;

fn write_type_at_depth(out: &mut String, table: &TypeTable, id: TypeId, depth: u32) {
    let ty = table.get(id);
    if write_leaf_type(out, ty) {
        return;
    }
    if depth >= TYPE_TEXT_RECURSION_LIMIT {
        // The stack is reused; should a walk ever start inside another, it
        // takes its own.
        TYPE_TEXT_STACK.with(|cell| match cell.try_borrow_mut() {
            Ok(mut stack) => write_nested_type(out, table, id, &mut stack),
            Err(_) => write_nested_type(out, table, id, &mut Vec::new()),
        });
        return;
    }
    let child = |out: &mut String, child: TypeId| write_type_at_depth(out, table, child, depth + 1);
    match ty {
        Type::Array { elem, len } => {
            out.push('[');
            write_u64(out, *len);
            out.push_str(" x ");
            child(out, *elem);
            out.push(']');
        }
        Type::Vector {
            elem,
            len,
            scalable,
        } => {
            out.push('<');
            if *scalable {
                out.push_str("vscale x ");
            }
            write_u64(out, u64::from(*len));
            out.push_str(" x ");
            child(out, *elem);
            out.push('>');
        }
        Type::Target { name, types, ints } => {
            out.push_str("target(");
            crate::names::write_quoted_bytes(out, name.as_bytes());
            for ty in types {
                out.push_str(", ");
                child(out, *ty);
            }
            for value in ints {
                out.push_str(", ");
                write_u64(out, u64::from(*value));
            }
            out.push(')');
        }
        Type::Struct {
            fields,
            packed,
            name: None,
        } => {
            if fields.is_empty() {
                out.push_str(if *packed { "<{}>" } else { "{}" });
                return;
            }
            out.push_str(if *packed { "<{ " } else { "{ " });
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                child(out, *field);
            }
            out.push_str(if *packed { " }>" } else { " }" });
        }
        Type::Function {
            ret,
            params,
            varargs,
        } => {
            child(out, *ret);
            out.push_str(" (");
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                child(out, *param);
            }
            if *varargs {
                if !params.is_empty() {
                    out.push_str(", ");
                }
                out.push_str("...");
            }
            out.push(')');
        }
        _ => unreachable!("write_leaf_type printed this type"),
    }
}

fn write_nested_type(
    out: &mut String,
    table: &TypeTable,
    id: TypeId,
    stack: &mut Vec<TypeTextItem>,
) {
    use TypeTextItem as Item;
    stack.clear();
    stack.push(Item::Type(id));
    while let Some(item) = stack.pop() {
        let id = match item {
            Item::Type(id) => id,
            Item::Text(text) => {
                out.push_str(text);
                continue;
            }
            Item::U64(value) => {
                write_u64(out, value);
                continue;
            }
        };
        let ty = table.get(id);
        if write_leaf_type(out, ty) {
            continue;
        }
        match ty {
            Type::Array { elem, len } => {
                out.push('[');
                write_u64(out, *len);
                out.push_str(" x ");
                stack.push(Item::Text("]"));
                stack.push(Item::Type(*elem));
            }
            Type::Vector {
                elem,
                len,
                scalable,
            } => {
                out.push('<');
                if *scalable {
                    out.push_str("vscale x ");
                }
                write_u64(out, u64::from(*len));
                out.push_str(" x ");
                stack.push(Item::Text(">"));
                stack.push(Item::Type(*elem));
            }
            Type::Target { name, types, ints } => {
                out.push_str("target(");
                crate::names::write_quoted_bytes(out, name.as_bytes());
                stack.push(Item::Text(")"));
                for value in ints.iter().rev() {
                    stack.push(Item::U64(u64::from(*value)));
                    stack.push(Item::Text(", "));
                }
                for ty in types.iter().rev() {
                    stack.push(Item::Type(*ty));
                    stack.push(Item::Text(", "));
                }
            }
            Type::Struct {
                fields,
                packed,
                name: None,
            } => {
                if fields.is_empty() {
                    out.push_str(if *packed { "<{}>" } else { "{}" });
                    continue;
                }
                out.push_str(if *packed { "<{ " } else { "{ " });
                stack.push(Item::Text(if *packed { " }>" } else { " }" }));
                for (index, field) in fields.iter().enumerate().rev() {
                    stack.push(Item::Type(*field));
                    if index > 0 {
                        stack.push(Item::Text(", "));
                    }
                }
            }
            Type::Function {
                ret,
                params,
                varargs,
            } => {
                stack.push(Item::Text(")"));
                if *varargs {
                    stack.push(Item::Text("..."));
                    if !params.is_empty() {
                        stack.push(Item::Text(", "));
                    }
                }
                for (index, param) in params.iter().enumerate().rev() {
                    stack.push(Item::Type(*param));
                    if index > 0 {
                        stack.push(Item::Text(", "));
                    }
                }
                stack.push(Item::Text(" ("));
                stack.push(Item::Type(*ret));
            }
            _ => unreachable!("write_leaf_type printed this type"),
        }
    }
}

pub fn write_i128(out: &mut String, value: i128) {
    if let Ok(value) = i64::try_from(value) {
        if value < 0 {
            out.push('-');
        }
        write_u64(out, value.unsigned_abs());
        return;
    }
    let mut magnitude = value.unsigned_abs();
    let mut buffer = [0u8; 40];
    let mut cursor = buffer.len();
    loop {
        cursor -= 1;
        buffer[cursor] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if value < 0 {
        cursor -= 1;
        buffer[cursor] = b'-';
    }
    out.push_str(core::str::from_utf8(&buffer[cursor..]).expect("decimal digits"));
}

pub fn write_u64(out: &mut String, mut value: u64) {
    if value < 10 {
        out.push(char::from(b'0' + value as u8));
        return;
    }
    if value < 100 {
        out.push(char::from(b'0' + (value / 10) as u8));
        out.push(char::from(b'0' + (value % 10) as u8));
        return;
    }
    let mut buffer = [0u8; 20];
    let mut cursor = buffer.len();
    loop {
        cursor -= 1;
        buffer[cursor] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.push_str(core::str::from_utf8(&buffer[cursor..]).expect("decimal digits"));
}

/// Display helper for a [`TypeId`].
pub struct TypeDisplay<'a> {
    table: &'a TypeTable,
    id: TypeId,
    limit: usize,
}

const TYPE_DISPLAY_MAX_DEPTH: usize = 64;

struct LimitedWriter<'a, 'b> {
    inner: &'a mut fmt::Formatter<'b>,
    remaining: usize,
}

impl fmt::Write for LimitedWriter<'_, '_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.remaining == 0 {
            return Ok(());
        }
        if text.len() <= self.remaining {
            self.remaining -= text.len();
            return self.inner.write_str(text);
        }
        let available = self.remaining.saturating_sub(3);
        let mut end = 0;
        for (index, ch) in text.char_indices() {
            let next = index + ch.len_utf8();
            if next > available {
                break;
            }
            end = next;
        }
        self.inner.write_str(&text[..end])?;
        self.remaining = 0;
        self.inner.write_str("...")
    }
}

fn fmt_type(
    table: &TypeTable,
    id: TypeId,
    out: &mut LimitedWriter<'_, '_>,
    depth: usize,
) -> fmt::Result {
    if out.remaining == 0 {
        return Ok(());
    }
    if depth >= TYPE_DISPLAY_MAX_DEPTH {
        return out.write_str("...");
    }
    match table.get(id) {
        Type::Void => out.write_str("void"),
        Type::Label => out.write_str("label"),
        Type::Token => out.write_str("token"),
        Type::X86Mmx => out.write_str("x86_mmx"),
        Type::Metadata => out.write_str("metadata"),
        Type::Opaque => out.write_str("opaque"),
        Type::Int(bits) => write!(out, "i{bits}"),
        Type::Byte(bits) => write!(out, "b{bits}"),
        Type::Float(kind) => out.write_str(kind.as_str()),
        Type::Pointer(0) => out.write_str("ptr"),
        Type::Pointer(addrspace) => write!(out, "ptr addrspace({addrspace})"),
        Type::Array { elem, len } => {
            write!(out, "[{len} x ")?;
            fmt_type(table, *elem, out, depth + 1)?;
            out.write_str("]")
        }
        Type::Vector {
            elem,
            len,
            scalable,
        } => {
            if *scalable {
                write!(out, "<vscale x {len} x ")?;
            } else {
                write!(out, "<{len} x ")?;
            }
            fmt_type(table, *elem, out, depth + 1)?;
            out.write_str(">")
        }
        Type::Target { name, types, ints } => {
            write!(out, "target(\"{name}\"")?;
            for ty in types {
                out.write_str(", ")?;
                fmt_type(table, *ty, out, depth + 1)?;
            }
            for value in ints {
                write!(out, ", {value}")?;
            }
            out.write_str(")")
        }
        Type::Struct {
            name: Some(name), ..
        } => {
            out.write_char('%')?;
            write_name(out, name)
        }
        Type::Struct {
            fields,
            packed,
            name: None,
        } => {
            if *packed {
                out.write_str("<{ ")?;
            } else {
                out.write_str("{ ")?;
            }
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    out.write_str(", ")?;
                }
                fmt_type(table, *field, out, depth + 1)?;
            }
            if *packed {
                out.write_str(" }>")
            } else {
                out.write_str(" }")
            }
        }
        Type::Function {
            ret,
            params,
            varargs,
        } => {
            fmt_type(table, *ret, out, depth + 1)?;
            out.write_str(" (")?;
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    out.write_str(", ")?;
                }
                fmt_type(table, *param, out, depth + 1)?;
            }
            if *varargs {
                if !params.is_empty() {
                    out.write_str(", ")?;
                }
                out.write_str("...")?;
            }
            out.write_char(')')
        }
    }
}

impl fmt::Display for TypeDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = LimitedWriter {
            inner: f,
            remaining: self.limit,
        };
        fmt_type(self.table, self.id, &mut out, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeply_nested_types_print_without_recursion() {
        let mut types = TypeTable::new();
        let mut id = types.int(8);
        for _ in 0..100_000 {
            id = types.array(id, 1);
        }
        let mut out = String::new();
        write_type(&mut out, &types, id);
        assert!(out.starts_with("[1 x [1 x "));
        assert!(out.ends_with("]]]"));
    }

    #[test]
    fn recursive_and_stack_type_printing_agree() {
        // write_type recurses to TYPE_TEXT_RECURSION_LIMIT and then walks
        // the rest on a stack: both must spell every kind of type alike.
        let mut types = TypeTable::new();
        let i8_ty = types.int(8);
        let i32_ty = types.int(32);
        let wide = types.int(1000);
        let ptr = types.pointer();
        let ptr5 = types.pointer_in(5);
        let half = types.float(FloatKind::Half);
        let named = types.named("pair");
        let vec4 = types.vector(i32_ty, 4, false);
        let scalable = types.vector(i8_ty, 16, true);
        let array = types.array(vec4, 3);
        let empty = types.intern(Type::Struct {
            fields: Vec::new(),
            packed: false,
            name: None,
        });
        let packed_empty = types.intern(Type::Struct {
            fields: Vec::new(),
            packed: true,
            name: None,
        });
        let literal = types.intern(Type::Struct {
            fields: vec![i32_ty, ptr, array, empty],
            packed: false,
            name: None,
        });
        let packed = types.intern(Type::Struct {
            fields: vec![literal, named, half, packed_empty],
            packed: true,
            name: None,
        });
        let target = types.intern(Type::Target {
            name: Arc::from("spirv.Image\"x"),
            types: vec![i32_ty, packed],
            ints: vec![0, 7],
        });
        let no_params = types.function(literal, Vec::new(), false);
        let only_varargs = types.function(ptr, Vec::new(), true);
        let function = types.function(packed, vec![ptr5, target, scalable, wide], true);
        let mut deep = function;
        for len in 0..(TYPE_TEXT_RECURSION_LIMIT + 5) {
            deep = match len % 3 {
                0 => types.array(deep, u64::from(len)),
                1 => types.function(i8_ty, vec![deep, i8_ty], false),
                _ => types.intern(Type::Struct {
                    fields: vec![deep, half],
                    packed: false,
                    name: None,
                }),
            };
        }
        for id in [
            i8_ty,
            wide,
            ptr5,
            named,
            scalable,
            array,
            empty,
            packed_empty,
            literal,
            packed,
            target,
            no_params,
            only_varargs,
            function,
            deep,
        ] {
            let mut recursive = String::new();
            write_type(&mut recursive, &types, id);
            let mut walked = String::new();
            write_nested_type(&mut walked, &types, id, &mut Vec::new());
            assert_eq!(recursive, walked);
        }
        let mut out = String::new();
        write_type(&mut out, &types, function);
        assert_eq!(
            out,
            "<{ { i32, ptr, [3 x <4 x i32>], {} }, %pair, half, <{}> }> (ptr addrspace(5), \
             target(\"spirv.Image\\22x\", i32, <{ { i32, ptr, [3 x <4 x i32>], {} }, %pair, half, \
             <{}> }>, 0, 7), <vscale x 16 x i8>, i1000, ...)"
        );
    }

    #[test]
    fn first_recursive_definition_is_the_one_that_closed_the_cycle() {
        let mut types = TypeTable::new();
        let i32_ty = types.int(32);
        // %rt1 = { i32, { i8, %rt2 } }; %rt2 = { %rt3 }; %rt3 = { %rt1 }:
        // the cycle closes when %rt3 is defined, as in C++.
        let rt2 = types.named("rt2");
        let rt3 = types.named("rt3");
        let i8_ty = types.int(8);
        let inner = types.intern(Type::Struct {
            fields: vec![i8_ty, rt2],
            packed: false,
            name: None,
        });
        let rt1 = types
            .define_named("rt1", vec![i32_ty, inner], false)
            .unwrap();
        types.define_named("rt2", vec![rt3], false).unwrap();
        let rt1_again = types.named("rt1");
        assert_eq!(rt1, rt1_again);
        types.define_named("rt3", vec![rt1], false).unwrap();
        assert_eq!(types.first_recursive_definition(&[rt1, rt2, rt3]), Some(2));
        // Without %rt3's body there is no cycle.
        assert_eq!(types.first_recursive_definition(&[rt1, rt2]), None);
        // A struct through a target type's parameters, as `subtypes()`.
        let t = types.named("t");
        let target = types.intern(Type::Target {
            name: "x".into(),
            types: vec![t],
            ints: Vec::new(),
        });
        types.define_named("t", vec![target], false).unwrap();
        assert_eq!(
            types.first_recursive_definition(&[rt1, t, rt2, rt3]),
            Some(1)
        );
    }

    #[test]
    fn interns_equal_types() {
        let mut types = TypeTable::new();
        let a = types.int(32);
        let b = types.int(32);
        let c = types.int(64);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(types.len(), 2);
        assert_eq!(types.display(a).to_string(), "i32");
    }

    #[test]
    fn named_structs_allow_forward_references() {
        let mut types = TypeTable::new();
        let node = types.named("node");
        let ptr = types.pointer();
        assert!(!types.is_defined(node));
        types.define_named("node", vec![ptr, ptr], false).unwrap();
        assert!(types.is_defined(node));
        assert_eq!(types.display(node).to_string(), "%node");
        assert!(types.define_named("node", vec![ptr], false).is_err());
    }

    #[test]
    fn aggregate_indexed_rejects_empty_and_invalid_paths() {
        let mut types = TypeTable::new();
        let i32_ty = types.int(32);
        let i8_ty = types.int(8);
        let arr = types.array(i8_ty, 2);
        let st = types.intern(Type::Struct {
            fields: vec![i32_ty, arr],
            packed: false,
            name: None,
        });
        assert_eq!(types.aggregate_indexed(st, &[]), None);
        assert_eq!(types.aggregate_indexed(st, &[0]), Some(i32_ty));
        assert_eq!(types.aggregate_indexed(st, &[1, 1]), Some(i8_ty));
        assert_eq!(types.aggregate_indexed(st, &[2]), None);
        assert_eq!(types.aggregate_indexed(st, &[1, 2]), None);
    }

    #[test]
    fn prints_aggregate_and_function_types() {
        let mut types = TypeTable::new();
        let i32_ty = types.int(32);
        let i8_ty = types.int(8);
        let arr = types.array(i8_ty, 4);
        let st = types.intern(Type::Struct {
            fields: vec![i32_ty, arr],
            packed: false,
            name: None,
        });
        assert_eq!(types.display(st).to_string(), "{ i32, [4 x i8] }");
        let fnty = types.function(i32_ty, vec![i32_ty, st], true);
        assert_eq!(
            types.display(fnty).to_string(),
            "i32 (i32, { i32, [4 x i8] }, ...)"
        );
    }
}
