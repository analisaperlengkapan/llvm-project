//! Which intrinsic a name means, and whether a function type is a valid
//! signature for it.
//!
//! This is `Intrinsic::lookupIntrinsicID`, `isSignatureValid` and `getName`
//! of `llvm/lib/IR/Intrinsics.cpp` over the tables that
//! `utils/rust-native/gen_intrinsics.py` makes from the same `.td` files. The
//! messages are LLVM's: LLParser and the verifier print them.

use std::fmt;

use crate::intrinsic_attrs::{
    DEFAULT_ARGS, INTRINSIC_INFO, INTRINSIC_NAMES, LONG_SIGNATURES, any_kind, iit,
};
use crate::intrinsics::NameTable;
use crate::ty::{FloatKind, Type, TypeId, TypeTable};

/// An intrinsic, by its place in [`INTRINSIC_NAMES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Intrinsic(u32);

/// The name of an intrinsic with the types it is overloaded on.
pub(crate) struct MangledName {
    pub(crate) text: String,
    /// One of the types is a struct without a name. LLVM adds a number then,
    /// as in `llvm.ssa.copy.s_s.0`.
    pub(crate) has_unnamed: bool,
}

impl MangledName {
    /// Whether a declaration can have this name.
    pub(crate) fn matches(&self, name: &str) -> bool {
        let Some(rest) = name.strip_prefix(self.text.as_str()) else {
            return false;
        };
        if !self.has_unnamed {
            return rest.is_empty();
        }
        rest.strip_prefix('.').is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    }
}

impl Intrinsic {
    /// The intrinsic that a function name refers to: its own name or, for an
    /// overloaded one, its name and a suffix after a dot. The suffix need not
    /// be the one the types give.
    pub(crate) fn lookup(name: &str) -> Option<Self> {
        let index = find_prefix(&INTRINSIC_NAMES, name.as_bytes())?;
        let intrinsic = Self(index as u32);
        (INTRINSIC_NAMES.name(index).len() == name.len() || intrinsic.is_overloaded())
            .then_some(intrinsic)
    }

    /// The name without the types.
    pub(crate) fn base_name(self) -> &'static str {
        std::str::from_utf8(INTRINSIC_NAMES.name(self.0 as usize)).unwrap_or_default()
    }

    /// Indexes of the function and the argument attributes.
    pub(crate) fn attribute_sets(self) -> (u16, u16) {
        let (function, arguments, _) = INTRINSIC_INFO[self.0 as usize];
        (function, arguments)
    }

    /// Whether it returns a struct, whatever its overload types.
    pub(crate) fn returns_struct(self) -> bool {
        matches!(
            self.signature().descriptors.first(),
            Some(Descriptor::Struct(_))
        )
    }

    /// How many arguments a call takes, without variable ones.
    pub(crate) fn param_count(self) -> usize {
        self.signature().params
    }

    /// How many arguments a declaration needs at least, and how many it has
    /// with those that have a default value.
    pub(crate) fn default_arguments(self) -> Option<(usize, usize)> {
        let at = DEFAULT_ARGS
            .binary_search_by_key(&self.0, |&(index, _, _)| u32::from(index))
            .ok()?;
        let (_, first, count) = DEFAULT_ARGS[at];
        Some((usize::from(first), usize::from(first) + usize::from(count)))
    }

    /// Whether the name carries types.
    pub(crate) fn is_overloaded(self) -> bool {
        self.signature().descriptors.iter().any(|descriptor| {
            matches!(
                descriptor,
                Descriptor::Overloaded { .. } | Descriptor::AnySameVecWidth { .. }
            )
        })
    }

    /// The name of the declaration for these overload types
    /// (`Intrinsic::getName`).
    pub(crate) fn mangled_name(self, types: &TypeTable, overloads: &[TypeId]) -> MangledName {
        let mut text = self.base_name().to_string();
        let mut has_unnamed = false;
        for &ty in overloads {
            text.push('.');
            has_unnamed |= crate::parser::push_mangled_type(types, ty, &mut text);
        }
        MangledName { text, has_unnamed }
    }

    /// The overload types that make `function` this intrinsic's type, or
    /// LLVM's message when none do.
    pub(crate) fn match_signature(
        self,
        types: &TypeTable,
        function: TypeId,
    ) -> Result<Vec<TypeId>, String> {
        let Type::Function {
            ret,
            params,
            varargs,
        } = types.get(function)
        else {
            return Err("intrinsic is not a function".to_string());
        };
        let signature = self.signature();
        let mut matcher = Matcher {
            types,
            overloads: Vec::new(),
            deferred: Vec::new(),
        };
        let mut rest = signature.descriptors.as_slice();
        matcher.check(*ret, &mut rest, Position::RETURN, false)?;
        if params.len() != signature.params {
            return Err(format!(
                "intrinsic has incorrect number of args. Expected {}, but got {}",
                signature.params,
                params.len()
            ));
        }
        for (index, &param) in params.iter().enumerate() {
            matcher.check(param, &mut rest, Position::argument(index), false)?;
        }
        for (ty, mut rest, position) in std::mem::take(&mut matcher.deferred) {
            matcher.check(ty, &mut rest, position, true)?;
        }
        if !rest.is_empty() {
            return Err("intrinsic has too few arguments!".to_string());
        }
        if *varargs != signature.varargs {
            return Err(if signature.varargs {
                "intrinsic was not defined with variable arguments!".to_string()
            } else {
                "intrinsic was defined with variable arguments!".to_string()
            });
        }
        Ok(matcher.overloads)
    }

    /// The type for these overload types (`Intrinsic::getType`). Only for
    /// what old intrinsics become: `None` for the types they do not have.
    pub(crate) fn function_type(
        self,
        types: &mut TypeTable,
        overloads: &[TypeId],
    ) -> Option<TypeId> {
        let signature = self.signature();
        let mut rest = signature.descriptors.as_slice();
        let mut next = overloads.iter().copied();
        let mut all = Vec::with_capacity(signature.params + 1);
        while !rest.is_empty() {
            all.push(build_type(types, &mut rest, overloads, &mut next)?);
        }
        let params = all.split_off(1);
        let ty = types.function(all[0], params, signature.varargs);
        self.match_signature(types, ty).is_ok().then_some(ty)
    }

    fn signature(self) -> Signature {
        let (_, _, packed) = INTRINSIC_INFO[self.0 as usize];
        if packed & 0x8000 != 0 {
            let start = usize::from(packed & 0x7fff);
            return Signature::decode(LONG_SIGNATURES.get(start..).unwrap_or_default());
        }
        // Four codes of four bits, the first in the lowest bits. Trailing
        // zeros end the signature and need no room.
        let codes: [u8; 4] = std::array::from_fn(|index| (packed >> (4 * index) & 15) as u8);
        Signature::decode(&codes)
    }
}

/// Takes the descriptors of one type off `rest` and makes that type
/// (`DecodeFixedType`). The nesting is that of the table, two deep.
fn build_type(
    types: &mut TypeTable,
    rest: &mut &[Descriptor],
    overloads: &[TypeId],
    next: &mut impl Iterator<Item = TypeId>,
) -> Option<TypeId> {
    let (descriptor, after) = rest.split_first()?;
    *rest = after;
    let overload = |index: usize| overloads.get(index).copied();
    Some(match *descriptor {
        Descriptor::Void => types.void(),
        Descriptor::Token => types.token(),
        Descriptor::Integer(bits) => types.int(bits),
        Descriptor::Float(kind) => types.float(kind),
        Descriptor::Pointer(addrspace) => types.pointer_in(addrspace),
        Descriptor::Overloaded { .. } | Descriptor::AnySameVecWidth { .. } => next.next()?,
        Descriptor::Match(index) => overload(index)?,
        Descriptor::VecElement(index) => types.vector_element(overload(index)?)?,
        Descriptor::OneNth {
            overload: index,
            divisor,
        } => {
            let (elem, len, scalable) = types.vector_info(overload(index)?)?;
            types.vector(elem, len.checked_div(divisor)?, scalable)
        }
        Descriptor::Vector { len, scalable } => {
            let elem = build_type(types, rest, overloads, next)?;
            types.vector(elem, len, scalable)
        }
        Descriptor::SameVecWidth(index) => {
            let elem = build_type(types, rest, overloads, next)?;
            match types.vector_info(overload(index)?) {
                Some((_, len, scalable)) => types.vector(elem, len, scalable),
                None => elem,
            }
        }
        Descriptor::Struct(len) => {
            let fields: Option<Vec<TypeId>> = (0..len)
                .map(|_| build_type(types, rest, overloads, next))
                .collect();
            types.intern(Type::Struct {
                fields: fields?,
                packed: false,
                name: None,
            })
        }
        _ => return None,
    })
}

/// The first index in `low..high` that is not `before` the wanted one.
fn partition(mut low: usize, mut high: usize, before: impl Fn(usize) -> bool) -> usize {
    while low < high {
        let middle = low + (high - low) / 2;
        if before(middle) {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

/// `lookupLLVMIntrinsicByName`: narrows the sorted table one dotted component
/// at a time and takes the last name that fits, if the whole of it does.
fn find_prefix(table: &NameTable, name: &[u8]) -> Option<usize> {
    if !name.starts_with(b"llvm.") {
        return None;
    }
    let (mut low, mut high) = (0, table.len());
    let mut found = 0;
    let mut end = b"llvm".len();
    while end < name.len() && low < high {
        found = low;
        let start = end + 1;
        end = name[start..]
            .iter()
            .position(|&byte| byte == b'.')
            .map_or(name.len(), |dot| start + dot);
        let prefix = &name[..end];
        let head = |index: usize| {
            let entry = table.name(index);
            entry.get(..end).unwrap_or(entry)
        };
        low = partition(low, high, |index| head(index) < prefix);
        // Most components have few names, so the end is near the start.
        let mut step = 1;
        while high - low > step && head(low + step) <= prefix {
            step *= 2;
        }
        let near = high.min(low + step);
        high = partition(low + step / 2, near, |index| head(index) <= prefix);
    }
    if low < high {
        found = low;
    }
    let entry = table.name(found);
    let rest = name.strip_prefix(entry)?;
    (!entry.is_empty() && (rest.is_empty() || rest[0] == b'.')).then_some(found)
}

/// One element of a signature (`IITDescriptor`). A vector is followed by its
/// element, a struct by its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Descriptor {
    Void,
    Token,
    Metadata,
    Mmx,
    Float(FloatKind),
    Target(&'static str),
    Integer(u32),
    Vector {
        len: u32,
        scalable: bool,
    },
    Pointer(u32),
    Struct(u32),
    /// Any type that fits the constraints becomes the next overload type.
    Overloaded {
        vector: u8,
        element: u8,
    },
    /// The types below are made from an earlier or later overload type.
    Match(usize),
    Extend(usize),
    Truncate(usize),
    OneNth {
        overload: usize,
        divisor: u32,
    },
    /// Followed by the element type.
    SameVecWidth(usize),
    /// An overload type itself, as wide as another one.
    AnySameVecWidth {
        reference: usize,
        element: u8,
    },
    VecElement(usize),
    Subdivide {
        overload: usize,
        times: u32,
    },
    BitcastToInt(usize),
}

/// The types of an intrinsic: the return type, then the parameters.
struct Signature {
    descriptors: Vec<Descriptor>,
    params: usize,
    varargs: bool,
}

impl Signature {
    /// `getIntrinsicInfoTableEntries`: 0 ends the list, except that it is
    /// `void` for the return type.
    fn decode(codes: &[u8]) -> Self {
        let mut signature = Self {
            descriptors: Vec::with_capacity(8),
            params: 0,
            varargs: false,
        };
        let mut codes = codes.iter().copied().peekable();
        signature.decode_type(&mut codes);
        while !matches!(codes.peek(), None | Some(&iit::DONE)) {
            if codes.next_if_eq(&iit::VARARG).is_some() {
                signature.varargs = true;
            } else {
                signature.decode_type(&mut codes);
                signature.params += 1;
            }
        }
        signature
    }

    /// `DecodeIITType`, with the nested types counted instead of recursion.
    fn decode_type(&mut self, codes: &mut std::iter::Peekable<impl Iterator<Item = u8>>) {
        let mut missing = 1;
        while missing > 0 {
            missing -= 1;
            // The table ends every signature with DONE, so a code that needs
            // a value always has one.
            let code = codes.next().unwrap_or_default();
            let mut value = || codes.next().unwrap_or_default();
            let mut overload = || usize::from(value());
            let descriptor = match code {
                iit::MMX => Descriptor::Mmx,
                iit::AMX => Descriptor::Target("x86_amx"),
                iit::TOKEN => Descriptor::Token,
                iit::METADATA => Descriptor::Metadata,
                iit::F16 => Descriptor::Float(FloatKind::Half),
                iit::BF16 => Descriptor::Float(FloatKind::BFloat),
                iit::F32 => Descriptor::Float(FloatKind::Float),
                iit::F64 => Descriptor::Float(FloatKind::Double),
                iit::F128 => Descriptor::Float(FloatKind::Fp128),
                iit::PPCF128 => Descriptor::Float(FloatKind::PpcFp128),
                iit::I1 => Descriptor::Integer(1),
                iit::I2 => Descriptor::Integer(2),
                iit::I4 => Descriptor::Integer(4),
                iit::I8 => Descriptor::Integer(8),
                iit::I16 => Descriptor::Integer(16),
                iit::I32 => Descriptor::Integer(32),
                iit::I64 => Descriptor::Integer(64),
                iit::I128 => Descriptor::Integer(128),
                iit::AARCH64_SVCOUNT => Descriptor::Target("aarch64.svcount"),
                iit::EXTERNREF => Descriptor::Target("wasm.externref"),
                iit::FUNCREF => Descriptor::Target("wasm.funcref"),
                iit::PTR => Descriptor::Pointer(0),
                iit::PTR_AS => Descriptor::Pointer(u32::from(value())),
                iit::ANY => {
                    // The number of the overload type: they come in order.
                    let _ = value();
                    let constraints = value();
                    Descriptor::Overloaded {
                        vector: constraints >> 4,
                        element: constraints & 15,
                    }
                }
                iit::MATCH => Descriptor::Match(overload()),
                iit::EXTEND_ARG => Descriptor::Extend(overload()),
                iit::TRUNC_ARG => Descriptor::Truncate(overload()),
                iit::ONE_NTH_ELTS_VEC_ARG => Descriptor::OneNth {
                    overload: overload(),
                    divisor: u32::from(value()).max(1),
                },
                iit::SAME_VEC_WIDTH_ARG => {
                    missing += 1;
                    Descriptor::SameVecWidth(overload())
                }
                iit::ANY_SAME_VEC_WIDTH_ARG => {
                    let _ = value();
                    Descriptor::AnySameVecWidth {
                        reference: usize::from(value()),
                        element: value(),
                    }
                }
                iit::STRUCT => {
                    let fields = u32::from(value()) + 2;
                    missing += fields;
                    Descriptor::Struct(fields)
                }
                iit::SUBDIVIDE2_ARG => Descriptor::Subdivide {
                    overload: overload(),
                    times: 1,
                },
                iit::SUBDIVIDE4_ARG => Descriptor::Subdivide {
                    overload: overload(),
                    times: 2,
                },
                iit::VEC_ELEMENT => Descriptor::VecElement(overload()),
                iit::VEC_OF_BITCASTS_TO_INT => Descriptor::BitcastToInt(overload()),
                _ => match vector_length(code) {
                    Some(len) => {
                        missing += 1;
                        Descriptor::Vector {
                            len,
                            scalable: codes.next_if_eq(&iit::SCALABLE_VEC).is_some(),
                        }
                    }
                    None => Descriptor::Void,
                },
            };
            self.descriptors.push(descriptor);
        }
    }
}

fn vector_length(code: u8) -> Option<u32> {
    Some(match code {
        iit::V1 => 1,
        iit::V2 => 2,
        iit::V3 => 3,
        iit::V4 => 4,
        iit::V6 => 6,
        iit::V8 => 8,
        iit::V10 => 10,
        iit::V16 => 16,
        iit::V32 => 32,
        iit::V64 => 64,
        iit::V128 => 128,
        iit::V256 => 256,
        iit::V512 => 512,
        iit::V1024 => 1024,
        iit::V2048 => 2048,
        iit::V4096 => 4096,
        _ => return None,
    })
}

/// Where in the function type a message is about (`MatchPosition`).
#[derive(Clone, Copy)]
struct Position {
    /// `None` for the return type.
    argument: Option<usize>,
    field: Option<usize>,
    element: bool,
}

impl Position {
    const RETURN: Self = Self {
        argument: None,
        field: None,
        element: false,
    };

    const fn argument(index: usize) -> Self {
        Self {
            argument: Some(index),
            field: None,
            element: false,
        }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.argument {
            None => f.write_str("intrinsic return")?,
            Some(index) => write!(f, "intrinsic argument {index}")?,
        }
        if let Some(field) = self.field {
            write!(f, " struct element {field}")?;
        }
        if self.element {
            f.write_str(" vector element")?;
        }
        Ok(())
    }
}

/// A type made from an overload type. It is compared and printed without
/// being added to the type table.
#[derive(Clone, Copy)]
struct Derived {
    /// Length and whether it is scalable, for a vector.
    vector: Option<(u32, bool)>,
    scalar: Scalar,
}

#[derive(Clone, Copy)]
enum Scalar {
    Type(TypeId),
    Int(u32),
    Float(FloatKind),
}

impl Derived {
    fn of(types: &TypeTable, ty: TypeId) -> Self {
        let (vector, scalar) = match types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => (Some((*len, *scalable)), *elem),
            _ => (None, ty),
        };
        Self {
            vector,
            scalar: match types.get(scalar) {
                Type::Int(bits) => Scalar::Int(*bits),
                Type::Float(kind) => Scalar::Float(*kind),
                _ => Scalar::Type(scalar),
            },
        }
    }

    fn is(self, types: &TypeTable, ty: TypeId) -> bool {
        let other = Self::of(types, ty);
        self.vector == other.vector
            && match (self.scalar, other.scalar) {
                (Scalar::Type(a), Scalar::Type(b)) => a == b,
                (Scalar::Int(a), Scalar::Int(b)) => a == b,
                (Scalar::Float(a), Scalar::Float(b)) => a == b,
                _ => false,
            }
    }

    /// Half as wide, or `None` where C++ has no such type.
    fn narrow(self) -> Option<Self> {
        let scalar = match self.scalar {
            Scalar::Int(bits) if bits >= 2 => Scalar::Int(bits / 2),
            Scalar::Float(FloatKind::Double) => Scalar::Float(FloatKind::Float),
            Scalar::Float(FloatKind::Float) => Scalar::Float(FloatKind::Half),
            _ => return None,
        };
        Some(Self { scalar, ..self })
    }

    fn display(self, types: &TypeTable) -> String {
        let scalar = match self.scalar {
            Scalar::Type(ty) => types.display(ty).to_string(),
            Scalar::Int(bits) => format!("i{bits}"),
            Scalar::Float(kind) => kind.as_str().to_string(),
        };
        match self.vector {
            Some((len, scalable)) => format!("<{} x {scalar}>", count(len, scalable)),
            None => scalar,
        }
    }
}

/// An `ElementCount` in a message.
fn count(len: u32, scalable: bool) -> String {
    format!("{}{len}", if scalable { "vscale x " } else { "" })
}

/// A type whose overload type comes later, with the signature from there on.
type Deferred<'a> = (TypeId, &'a [Descriptor], Position);

struct Matcher<'a> {
    types: &'a TypeTable,
    overloads: Vec<TypeId>,
    deferred: Vec<Deferred<'a>>,
}

impl<'a> Matcher<'a> {
    fn vector(&self, ty: TypeId) -> Option<(TypeId, u32, bool)> {
        match self.types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => Some((*elem, *len, *scalable)),
            _ => None,
        }
    }

    /// `checkElementConstraint`: whether `ty` fits, and what does.
    fn element_fits(&self, ty: TypeId, constraint: u8) -> (bool, &'static str) {
        let scalar = self.vector(ty).map_or(ty, |(elem, _, _)| elem);
        let scalar = self.types.get(scalar);
        match constraint {
            any_kind::EC_INTEGER => (matches!(scalar, Type::Int(_)), "integer"),
            any_kind::EC_FLOAT => (matches!(scalar, Type::Float(_)), "fp"),
            any_kind::EC_POINTER => (matches!(scalar, Type::Pointer(_)), "pointer"),
            _ => {
                debug_assert_eq!(constraint, any_kind::EC_NONE);
                (true, "value")
            }
        }
    }

    /// `matchIntrinsicType`: takes the descriptors of one type off `rest` and
    /// checks `ty` against them. The nesting is that of the table, two deep.
    fn check(
        &mut self,
        ty: TypeId,
        rest: &mut &'a [Descriptor],
        position: Position,
        is_deferred: bool,
    ) -> Result<(), String> {
        let types = self.types;
        let here = *rest;
        let Some((descriptor, after)) = here.split_first() else {
            let what = if position.argument.is_none() {
                "returns"
            } else {
                "arguments"
            };
            return Err(format!("{position} too many {what}"));
        };
        *rest = after;
        let got = || types.display(ty);
        let expect = |valid: bool, expected: &str| {
            if valid {
                Ok(())
            } else {
                Err(format!(
                    "{position} type expected {expected}, but got {}",
                    got()
                ))
            }
        };
        // `defer` or the overload type `index`.
        let overload = |this: &mut Self, index: usize| match this.overloads.get(index) {
            Some(&ty) => Ok(Some(ty)),
            // Only a wrong table leaves one out until the end.
            None if is_deferred => Err(format!("{position} has no overload type {index}")),
            None => {
                this.deferred.push((ty, here, position));
                Ok(None)
            }
        };
        let bad_overload = |qualifier: &str, expected: &str, index: usize, overload: TypeId| {
            Err(format!(
                "{position} is {qualifier} overload type {index}, so overload type {index} \
                 expected {expected}, but got {}",
                types.display(overload)
            ))
        };
        let bad_dependent = |qualifier: &str, expected: &str, index: usize, overload: TypeId| {
            Err(format!(
                "{position} type ({qualifier} overload type {index}) expected {expected} \
                 (overload type {index} is {}), but got {}",
                types.display(overload),
                got()
            ))
        };
        let derived = |qualifier: &str, expected: Derived, index: usize, overload: TypeId| {
            if expected.is(types, ty) {
                Ok(())
            } else {
                bad_dependent(qualifier, &expected.display(types), index, overload)
            }
        };
        match *descriptor {
            Descriptor::Void => expect(matches!(types.get(ty), Type::Void), "void"),
            Descriptor::Token => expect(matches!(types.get(ty), Type::Token), "token"),
            Descriptor::Metadata => expect(matches!(types.get(ty), Type::Metadata), "metadata"),
            Descriptor::Mmx => {
                let valid = matches!(types.get(ty), Type::X86Mmx)
                    || self.vector(ty).is_some_and(|(elem, len, scalable)| {
                        len == 1 && !scalable && matches!(types.get(elem), Type::Int(64))
                    });
                expect(valid, "x86_mmx (<1 x i64>)")
            }
            Descriptor::Float(kind) => expect(
                matches!(types.get(ty), Type::Float(other) if *other == kind),
                kind.as_str(),
            ),
            Descriptor::Target(name) => expect(
                matches!(types.get(ty), Type::Target { name: other, .. } if **other == *name),
                name,
            ),
            Descriptor::Integer(bits) => expect(
                matches!(types.get(ty), Type::Int(other) if *other == bits),
                &format!("i{bits}"),
            ),
            Descriptor::Vector { len, scalable } => {
                let scale = if scalable { "vscale " } else { "" };
                let Some((elem, ..)) = self.vector(ty).filter(|&(_, other, other_scalable)| {
                    (other, other_scalable) == (len, scalable)
                }) else {
                    return expect(false, &format!("{scale}vector with {len} elements"));
                };
                let element = Position {
                    element: true,
                    ..position
                };
                self.check(elem, rest, element, is_deferred)
            }
            Descriptor::Pointer(0) => expect(matches!(types.get(ty), Type::Pointer(0)), "ptr"),
            Descriptor::Pointer(addrspace) => expect(
                matches!(types.get(ty), Type::Pointer(other) if *other == addrspace),
                &format!("ptr addrspace({addrspace})"),
            ),
            Descriptor::Struct(len) => match types.get(ty) {
                Type::Struct {
                    fields,
                    packed: false,
                    name: None,
                } if fields.len() == len as usize => {
                    for (index, &field) in fields.iter().enumerate() {
                        let place = Position {
                            field: Some(index),
                            ..position
                        };
                        self.check(field, rest, place, is_deferred)?;
                    }
                    Ok(())
                }
                _ => expect(
                    false,
                    &format!("literal non-packed struct with {len} elements"),
                ),
            },
            Descriptor::Overloaded { vector, element } => {
                let index = self.overloads.len();
                self.overloads.push(ty);
                let expect = |valid: bool, expected: &str| {
                    if valid {
                        Ok(())
                    } else {
                        Err(format!(
                            "{position} type (overload type {index}) expected {expected}, but got {}",
                            got()
                        ))
                    }
                };
                if matches!(types.get(ty), Type::Token) {
                    return expect(false, "any manglable type");
                }
                let is_vector = self.vector(ty).is_some();
                let shape_fits = match vector {
                    any_kind::VC_VECTOR => is_vector,
                    any_kind::VC_SCALAR => !is_vector,
                    _ => {
                        debug_assert_eq!(vector, any_kind::VC_NONE);
                        true
                    }
                };
                let (element_fits, kind) = self.element_fits(ty, element);
                let expected = match (element, vector) {
                    (any_kind::EC_NONE, any_kind::VC_VECTOR) => "any vector type".to_string(),
                    (any_kind::EC_NONE, _) => "any scalar type".to_string(),
                    (_, any_kind::VC_VECTOR) => format!("any {kind} vector"),
                    (_, any_kind::VC_SCALAR) => format!("any {kind} type"),
                    _ => format!("any {kind} or {kind} vector"),
                };
                expect(shape_fits && element_fits, &expected)
            }
            Descriptor::Match(index) => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                if ty == overload {
                    return Ok(());
                }
                Err(format!(
                    "{position} type (matching overload type {index}) expected {}, but got {}",
                    types.display(overload),
                    got()
                ))
            }
            Descriptor::Extend(index) | Descriptor::Truncate(index) => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                let from = Derived::of(types, overload);
                let extends = matches!(descriptor, Descriptor::Extend(_));
                let qualifier = if extends { "extended" } else { "truncated" };
                let to = match from.scalar {
                    Scalar::Int(bits) if extends => bits.checked_mul(2).map(|bits| Derived {
                        scalar: Scalar::Int(bits),
                        ..from
                    }),
                    Scalar::Int(_) => from.narrow(),
                    _ => None,
                };
                match to {
                    Some(to) => derived(qualifier, to, index, overload),
                    None => bad_overload(qualifier, "int or vector of int", index, overload),
                }
            }
            Descriptor::OneNth {
                overload: index,
                divisor,
            } => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                let qualifier = format!("1/nth (n={divisor}) elements vector of");
                let from = Derived::of(types, overload);
                let Some((len, scalable)) = from.vector else {
                    return bad_overload(&qualifier, "vector", index, overload);
                };
                if !len.is_multiple_of(divisor) {
                    let expected = format!("vector with multiple of {divisor} elements");
                    return bad_overload(&qualifier, &expected, index, overload);
                }
                let to = Derived {
                    vector: Some((len / divisor, scalable)),
                    ..from
                };
                derived(&qualifier, to, index, overload)
            }
            Descriptor::SameVecWidth(index) => {
                let Some(overload) = overload(self, index)? else {
                    // The element type is checked with it later.
                    *rest = rest.get(1..).unwrap_or_default();
                    return Ok(());
                };
                let qualifier = "same vector width of";
                match (self.vector(overload), self.vector(ty)) {
                    (Some(_), None) => bad_dependent(qualifier, "vector", index, overload),
                    (None, Some(_)) => bad_dependent(qualifier, "scalar", index, overload),
                    (None, None) => self.check(ty, rest, position, is_deferred),
                    (Some((_, len, scalable)), Some((elem, other, other_scalable))) => {
                        if (len, scalable) != (other, other_scalable) {
                            let expected = format!("vector with {} elements", count(len, scalable));
                            return bad_dependent(qualifier, &expected, index, overload);
                        }
                        let element = Position {
                            element: true,
                            ..position
                        };
                        self.check(elem, rest, element, is_deferred)
                    }
                }
            }
            Descriptor::AnySameVecWidth { reference, element } => {
                if !is_deferred {
                    self.overloads.push(ty);
                    // The type it is as wide as may come later, but it is not
                    // this one.
                    if reference + 1 >= self.overloads.len() {
                        self.deferred.push((ty, here, position));
                        return Ok(());
                    }
                }
                let Some(overload) = overload(self, reference)? else {
                    return Ok(());
                };
                let (fits, kind) = self.element_fits(ty, element);
                let width = self.vector(ty).map(|(_, len, scalable)| (len, scalable));
                let wanted = self
                    .vector(overload)
                    .map(|(_, len, scalable)| (len, scalable));
                if width == wanted && fits {
                    return Ok(());
                }
                let expected = match wanted {
                    Some((len, scalable)) => {
                        format!("{kind} vector with {} elements", count(len, scalable))
                    }
                    None => format!("scalar {kind}"),
                };
                bad_dependent("same vector width of", &expected, reference, overload)
            }
            Descriptor::VecElement(index) => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                let qualifier = "vector element of";
                let Some((elem, ..)) = self.vector(overload) else {
                    return bad_overload(qualifier, "vector", index, overload);
                };
                derived(qualifier, Derived::of(types, elem), index, overload)
            }
            Descriptor::Subdivide {
                overload: index,
                times,
            } => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                let qualifier = format!("subdivided by {} vector of", 1 << times);
                let mut to = Some(Derived::of(types, overload)).filter(|to| to.vector.is_some());
                for _ in 0..times {
                    to = to.and_then(|to| {
                        let (len, scalable) = to.vector?;
                        Some(Derived {
                            vector: Some((len.checked_mul(2)?, scalable)),
                            ..to.narrow()?
                        })
                    });
                }
                match to {
                    Some(to) => derived(&qualifier, to, index, overload),
                    None => bad_overload(&qualifier, "vector", index, overload),
                }
            }
            Descriptor::BitcastToInt(index) => {
                let Some(overload) = overload(self, index)? else {
                    return Ok(());
                };
                let qualifier = "vector of bitcasts to int of";
                let from = Derived::of(types, overload);
                let bits = match from.scalar {
                    Scalar::Int(bits) => Some(bits),
                    Scalar::Float(kind) => Some(kind.bits()),
                    // Without a size, C++ has no such integer.
                    Scalar::Type(_) => None,
                };
                match (from.vector, bits) {
                    (Some(_), Some(bits)) => {
                        let to = Derived {
                            scalar: Scalar::Int(bits),
                            ..from
                        };
                        derived(qualifier, to, index, overload)
                    }
                    _ => bad_overload(qualifier, "vector", index, overload),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Descriptor, Intrinsic};
    use crate::intrinsic_attrs::INTRINSIC_NAMES;
    use crate::module::Module;
    use crate::ty::Type;

    #[test]
    fn every_intrinsic_has_a_name_and_a_signature() {
        let mut overloaded = 0;
        for index in 0..INTRINSIC_NAMES.len() {
            let intrinsic = Intrinsic(index as u32);
            let name = intrinsic.base_name();
            assert_eq!(Intrinsic::lookup(name), Some(intrinsic), "{name}");
            let suffixed = Intrinsic::lookup(&format!("{name}.x0"));
            if intrinsic.is_overloaded() {
                overloaded += 1;
                assert_eq!(suffixed, Some(intrinsic), "{name}");
            } else {
                assert_ne!(suffixed, Some(intrinsic), "{name}");
            }
            // Every reference is to an overload type that the signature has.
            let signature = intrinsic.signature();
            let count = signature
                .descriptors
                .iter()
                .filter(|descriptor| {
                    matches!(
                        descriptor,
                        Descriptor::Overloaded { .. } | Descriptor::AnySameVecWidth { .. }
                    )
                })
                .count();
            for descriptor in &signature.descriptors {
                if let Descriptor::Match(overload)
                | Descriptor::Extend(overload)
                | Descriptor::Truncate(overload)
                | Descriptor::OneNth { overload, .. }
                | Descriptor::SameVecWidth(overload)
                | Descriptor::AnySameVecWidth {
                    reference: overload,
                    ..
                }
                | Descriptor::VecElement(overload)
                | Descriptor::Subdivide { overload, .. }
                | Descriptor::BitcastToInt(overload) = *descriptor
                {
                    assert!(overload < count, "{name}: {overload} of {count}");
                }
            }
        }
        assert!(overloaded > 1000, "{overloaded}");
    }

    #[test]
    fn a_name_belongs_to_the_longest_intrinsic_it_starts_with() {
        let base = |name: &str| Intrinsic::lookup(name).map(Intrinsic::base_name);
        assert_eq!(
            base("llvm.vector.splice.right.v4i32"),
            Some("llvm.vector.splice.right")
        );
        assert_eq!(
            base("llvm.memcpy.inline.p0.p0.i64"),
            Some("llvm.memcpy.inline")
        );
        assert_eq!(base("llvm.memcpy.p0.p0.i64"), Some("llvm.memcpy"));
        assert_eq!(base("llvm.vector.splice"), None);
        assert_eq!(base("llvm.trap.x"), None);
        assert_eq!(base("llvm."), None);
        assert_eq!(base("trap"), None);
    }

    #[test]
    fn any_function_type_can_be_matched() {
        // No type may make the match fail in another way than with a message.
        let mut module = Module::default();
        let i32_ty = module.types.int(32);
        let ptr = module.types.pointer_in(0);
        let half = module.types.float(crate::ty::FloatKind::Half);
        let vector = module.types.vector(half, 3, true);
        let pair = module.types.intern(Type::Struct {
            fields: vec![i32_ty, vector],
            packed: false,
            name: None,
        });
        let functions: Vec<_> = [i32_ty, ptr, vector, pair]
            .into_iter()
            .flat_map(|ty| (0..6).map(move |count| (ty, count)))
            .map(|(ty, count)| module.types.function(ty, vec![ty; count], count % 2 == 1))
            .collect();
        for index in 0..INTRINSIC_NAMES.len() {
            let intrinsic = Intrinsic(index as u32);
            for &function in &functions {
                assert!(matches!(module.types.get(function), Type::Function { .. }));
                if let Ok(overloads) = intrinsic.match_signature(&module.types, function) {
                    let name = intrinsic.mangled_name(&module.types, &overloads).text;
                    assert_eq!(Intrinsic::lookup(&name), Some(intrinsic), "{name}");
                }
            }
        }
    }
}
