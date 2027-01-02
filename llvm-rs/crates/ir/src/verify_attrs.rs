//! The attribute checks of C++'s `Verifier`: `verifyFunctionAttrs` and
//! `verifyParameterAttrs`, for functions and for the calls `visitCallBase`
//! checks.
//!
//! Nearly every list passes, and a module repeats the same few lists on
//! thousands of calls. So a list is first summed up in an [`AttrFacts`]: the
//! kinds it has as bits, and the few numbers a check compares with a type.
//! The facts of a group are kept, and tell in a few bit operations whether
//! any check can fail. Only then do the checks run one by one, in C++'s
//! order and with its messages, on an [`Effective`] list.
//!
//! Like C++'s `Check`, a failure ends the function that made it: the rest of
//! that list, of that call or of that function's attributes is not checked.

use std::rc::Rc;
use std::sync::Arc;

use llvm_rust_support::{Error, FastHashMap};

use crate::attrs::{
    ATTRIBUTES, FN_ATTR, MEMORY_EFFECT_ARG, MEMORY_EFFECT_INACCESSIBLE, MEMORY_EFFECT_OTHER,
    PARAM_ATTR, RET_ATTR, allockind_errors, attribute_kind, attribute_name, is_absent_vscale_range,
    parse_allockind, parse_captures, parse_memory_attribute_parts, parse_u32_pair,
};
use crate::constant::ConstKind;
use crate::function::{FuncId, Function, LocalId};
use crate::inst::{Attribute, CallData, CastOp, InstKind, TailKind};
use crate::linkage::Linkage;
use crate::module::Module;
use crate::names::unescape_lexed_name;
use crate::print::printed_attribute;
use crate::ty::{Type, TypeId};
use crate::value::{Operand, OperandKind};
use crate::verify::{
    Dump, MAX_CALL_ERRORS, VerifyError, primitive_scalar_bits, push_dumps, signed_constant_value,
    with_arg_dump, with_local_dump, without_dump,
};
use crate::verify_gc::GcChecks;
use crate::verify_global_metadata::GlobalMetadataChecks;
use crate::verify_metadata_checks::MAXIMUM_ALIGNMENT;

/// A set of attribute kinds: bit `n` is `ATTRIBUTES[n]`.
type Kinds = u128;

const _: () = assert!(ATTRIBUTES.len() <= Kinds::BITS as usize);

const fn same_text(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The set of the named kinds.
const fn kinds(names: &[&str]) -> Kinds {
    let mut set = 0;
    let mut at = 0;
    while at < names.len() {
        let mut kind = 0;
        // Out of bounds, a compile error, for a name LLVM does not have.
        while !same_text(ATTRIBUTES[kind].0, names[at]) {
            kind += 1;
        }
        set |= 1 << kind;
        at += 1;
    }
    set
}

/// The kinds that may appear in one of the `positions`.
const fn kinds_at(positions: u8) -> Kinds {
    let mut set = 0;
    let mut kind = 0;
    while kind < ATTRIBUTES.len() {
        if ATTRIBUTES[kind].1 & positions != 0 {
            set |= 1 << kind;
        }
        kind += 1;
    }
    set
}

const FN_KINDS: Kinds = kinds_at(FN_ATTR);
const PARAM_KINDS: Kinds = kinds_at(PARAM_ATTR);
const RET_KINDS: Kinds = kinds_at(RET_ATTR);

const ALIGN: Kinds = kinds(&["align"]);
const ALIGNSTACK: Kinds = kinds(&["alignstack"]);
const ALLOCKIND: Kinds = kinds(&["allockind"]);
const ALLOCSIZE: Kinds = kinds(&["allocsize"]);
const ALWAYSINLINE: Kinds = kinds(&["alwaysinline"]);
const BUILTIN: Kinds = kinds(&["builtin"]);
const BYREF: Kinds = kinds(&["byref"]);
const BYVAL: Kinds = kinds(&["byval"]);
const CAPTURES: Kinds = kinds(&["captures"]);
const COLD: Kinds = kinds(&["cold"]);
const DENORMAL_FPENV: Kinds = kinds(&["denormal_fpenv"]);
pub(crate) const ELEMENTTYPE: Kinds = kinds(&["elementtype"]);
const HOT: Kinds = kinds(&["hot"]);
const IMMARG: Kinds = kinds(&["immarg"]);
const INALLOCA: Kinds = kinds(&["inalloca"]);
pub(crate) const INREG: Kinds = kinds(&["inreg"]);
const JUMPTABLE: Kinds = kinds(&["jumptable"]);
const MEMORY: Kinds = kinds(&["memory"]);
const MINSIZE: Kinds = kinds(&["minsize"]);
const NAKED: Kinds = kinds(&["naked"]);
const NEST: Kinds = kinds(&["nest"]);
const NOFPCLASS: Kinds = kinds(&["nofpclass"]);
const NOINLINE: Kinds = kinds(&["noinline"]);
const NOSYNC: Kinds = kinds(&["nosync"]);
const NOUNWIND: Kinds = kinds(&["nounwind"]);
const OPTDEBUG: Kinds = kinds(&["optdebug"]);
const OPTNONE: Kinds = kinds(&["optnone"]);
const OPTSIZE: Kinds = kinds(&["optsize"]);
const PREALLOCATED: Kinds = kinds(&["preallocated"]);
const RANGE: Kinds = kinds(&["range"]);
const READNONE: Kinds = kinds(&["readnone"]);
const READONLY: Kinds = kinds(&["readonly"]);
pub(crate) const RETURNED: Kinds = kinds(&["returned"]);
const SANITIZE_CONCURRENCY: Kinds = kinds(&["sanitize_concurrency"]);
const SANITIZE_REALTIME: Kinds = kinds(&["sanitize_realtime"]);
const SANITIZE_REALTIME_BLOCKING: Kinds = kinds(&["sanitize_realtime_blocking"]);
const SANITIZE_THREAD: Kinds = kinds(&["sanitize_thread"]);
const SIGNEXT: Kinds = kinds(&["signext"]);
const SPECULATABLE: Kinds = kinds(&["speculatable"]);
pub(crate) const SRET: Kinds = kinds(&["sret"]);
const SWIFTASYNC: Kinds = kinds(&["swiftasync"]);
const SWIFTERROR: Kinds = kinds(&["swifterror"]);
const SWIFTSELF: Kinds = kinds(&["swiftself"]);
const VSCALE_RANGE: Kinds = kinds(&["vscale_range"]);
const WILLRETURN: Kinds = kinds(&["willreturn"]);
const WRITABLE: Kinds = kinds(&["writable"]);
const WRITEONLY: Kinds = kinds(&["writeonly"]);
const ZEROEXT: Kinds = kinds(&["zeroext"]);

/// The attributes whose type is copied, so it needs a size.
const SIZED_TYPES: Kinds = BYVAL | BYREF | INALLOCA | PREALLOCATED;

/// `AttributeFuncs::typeIncompatible`: kinds that only apply to pointers.
const POINTER_ONLY: Kinds = kinds(&[
    "noalias",
    "nonnull",
    "readnone",
    "readonly",
    "dereferenceable",
    "dereferenceable_or_null",
    "writable",
    "dead_on_unwind",
    "initializes",
    "captures",
    "dead_on_return",
    "nofree",
    "nofreeobj",
    "nest",
    "swifterror",
    "preallocated",
    "inalloca",
    "byval",
    "sret",
    "byref",
    "elementtype",
    "allocptr",
]);

/// Pairs of parameter attributes that exclude each other, in the order of
/// `verifyParameterAttrs`.
const PARAM_CONFLICTS: [(Kinds, &str); 9] = [
    (
        INALLOCA | READONLY,
        "Attributes 'inalloca and readonly' are incompatible!",
    ),
    (
        SRET | RETURNED,
        "Attributes 'sret and returned' are incompatible!",
    ),
    (
        ZEROEXT | SIGNEXT,
        "Attributes 'zeroext and signext' are incompatible!",
    ),
    (
        READNONE | READONLY,
        "Attributes 'readnone and readonly' are incompatible!",
    ),
    (
        READNONE | WRITEONLY,
        "Attributes 'readnone and writeonly' are incompatible!",
    ),
    (
        READONLY | WRITEONLY,
        "Attributes 'readonly and writeonly' are incompatible!",
    ),
    (
        NOINLINE | ALWAYSINLINE,
        "Attributes 'noinline and alwaysinline' are incompatible!",
    ),
    (
        WRITABLE | READNONE,
        "Attributes writable and readnone are incompatible!",
    ),
    (
        WRITABLE | READONLY,
        "Attributes writable and readonly are incompatible!",
    ),
];

/// The same for function attributes, in the order of `verifyFunctionAttrs`.
const FN_CONFLICTS: [(Kinds, &str); 8] = [
    (
        NOINLINE | ALWAYSINLINE,
        "Attributes 'noinline and alwaysinline' are incompatible!",
    ),
    (
        OPTNONE | OPTSIZE,
        "Attributes 'optsize and optnone' are incompatible!",
    ),
    (
        OPTNONE | MINSIZE,
        "Attributes 'minsize and optnone' are incompatible!",
    ),
    (
        OPTNONE | OPTDEBUG,
        "Attributes 'optdebug and optnone' are incompatible!",
    ),
    (
        SANITIZE_REALTIME | SANITIZE_REALTIME_BLOCKING,
        "Attributes 'sanitize_realtime and sanitize_realtime_blocking' are incompatible!",
    ),
    (
        SANITIZE_THREAD | SANITIZE_CONCURRENCY,
        "Attributes 'sanitize_thread and sanitize_concurrency' are incompatible!",
    ),
    (
        OPTDEBUG | OPTSIZE,
        "Attributes 'optsize and optdebug' are incompatible!",
    ),
    (
        OPTDEBUG | MINSIZE,
        "Attributes 'minsize and optdebug' are incompatible!",
    ),
];

/// Whether `set` has every kind of `all`.
const fn has_all(set: Kinds, all: Kinds) -> bool {
    set & all == all
}

/// `Verifier::verifyParameterAttrs`: at most one of these, with `inreg`
/// counting as `sret`.
const fn abi_attributes_conflict(set: Kinds) -> bool {
    let set = if set & INREG != 0 {
        (set & !INREG) | SRET
    } else {
        set
    };
    (set & (BYVAL | INALLOCA | PREALLOCATED | SRET | NEST | BYREF)).count_ones() > 1
}

/// How the checks read a string attribute.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StringRule {
    /// A `StrBoolAttr`: empty, `true` or `false`. Checked on parameters too.
    Bool,
    /// A function attribute with values of its own, checked by
    /// `string_value_ok`.
    Value,
    /// A function attribute checked against others or against the signature.
    Related,
    /// A function attribute that only `Related` ones ask for.
    Operand,
}

/// `Attributes.td`'s `StrBoolAttr`s. `verifyAttributeTypes` checks them.
const BOOL_STRINGS: [&str; 8] = [
    "allow_direct_access_in_hot_patch_function",
    "loader-replaceable",
    "marked_for_windows_hot_patching",
    "no-inline-line-tables",
    "no-jump-tables",
    "no-signed-zeros-fp-math",
    "profile-sample-accurate",
    "use-sample-profile",
];

/// The rule for the string attribute `name`; `None` when nothing checks it.
fn string_rule(name: &str) -> Option<StringRule> {
    Some(match name {
        "frame-pointer"
        | "align-loops"
        | "tail-pad-to-size"
        | "tail-pad-value"
        | "patchable-function-prefix"
        | "patchable-function-entry"
        | "patchable-function-entry-section"
        | "warn-stack-size"
        | "unsafe-stack-size"
        | "nvvm.abi_preserve"
        | "nvvm.abi_preserve_control"
        | "sign-return-address"
        | "branch-target-enforcement"
        | "branch-protection-pauth-lr"
        | "guarded-control-stack"
        | "target-features" => StringRule::Value,
        "aarch64_pstate_sm_enabled"
        | "aarch64_new_za"
        | "aarch64_in_za"
        | "aarch64_inout_za"
        | "aarch64_out_za"
        | "aarch64_preserves_za"
        | "aarch64_new_zt0"
        | "aarch64_in_zt0"
        | "aarch64_inout_zt0"
        | "aarch64_out_zt0"
        | "aarch64_preserves_zt0"
        | "alloc-variant-zeroed"
        | "sign-return-address-key"
        | "sign-return-address-harden"
        | "modular-format"
        | "mnop-mcount"
        | "mrecord-mcount"
        | "oracle-function" => StringRule::Related,
        "aarch64_pstate_sm_compatible"
        | "aarch64_za_state_agnostic"
        | "alloc-family"
        | "ptrauth-returns"
        | "fentry-call" => StringRule::Operand,
        _ if BOOL_STRINGS.contains(&name) => StringRule::Bool,
        _ => return None,
    })
}

/// `StringRef::getAsInteger(10, unsigned)`: digits only.
fn parse_unsigned(value: &str) -> Option<u32> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// `StringRef::getAsInteger(10, uint64_t)`: digits only, for an alignment
/// that may exceed `u32` (`Value::MaximumAlignment` is `1 << 32`).
fn parse_alignment(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn bool_ok(value: &str) -> bool {
    matches!(value, "" | "true" | "false")
}

/// Whether a `StringRule::Value` attribute's value passes on its own.
fn string_value_ok(name: &str, value: &str) -> bool {
    match name {
        "frame-pointer" => matches!(
            value,
            "all" | "non-leaf" | "none" | "reserved" | "non-leaf-no-reserve"
        ),
        "patchable-function-entry-section" => !value.is_empty(),
        "align-loops" => {
            parse_alignment(value).is_some_and(|n| n.is_power_of_two() && n <= 1 << 32)
        }
        "sign-return-address" => matches!(value, "none" | "all" | "non-leaf"),
        "branch-target-enforcement" | "branch-protection-pauth-lr" | "guarded-control-stack" => {
            bool_ok(value)
        }
        "target-features" => {
            value.is_empty()
                || value
                    .split(',')
                    .all(|feature| feature.starts_with(['+', '-']))
        }
        _ => parse_unsigned(value).is_some(),
    }
}

/// The name and the value of a string attribute's text, `"name"="value"` or
/// `"name"`, both still escaped.
fn split_string_attribute(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.strip_prefix('"')?.split_once('"')?;
    let value = rest
        .strip_prefix("=\"")
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or("");
    Some((name, value))
}

/// What the checks need to know about one attribute list.
#[derive(Clone, Copy, Default)]
pub(crate) struct AttrFacts {
    kinds: Kinds,
    /// The type of `byval`, `byref`, `inalloca` or `preallocated`. A list
    /// with two of them fails before their types are read.
    sized_type: Option<TypeId>,
    /// The width of `range(iN ...)`.
    range_bits: u32,
    /// The parameters `allocsize(a, b)` names.
    allocsize: (u32, Option<u32>),
    flags: u8,
}

impl AttrFacts {
    /// Has a string attribute.
    const STRINGS: u8 = 1;
    /// Has a string attribute that fails on parameters and functions.
    const BAD_BOOL: u8 = 1 << 1;
    /// Has a string attribute that may fail on a function.
    const FN_STRINGS: u8 = 1 << 2;
    /// `captures(ret: ...)` captures more than the rest of the list.
    const RET_CAPTURES: u8 = 1 << 3;
    /// `memory(...)` does not write argument memory.
    const ARGMEM_NOT_WRITTEN: u8 = 1 << 4;
    /// `allockind` or `vscale_range` may fail, whatever the function.
    const FN_NUMBERS: u8 = 1 << 5;

    pub(crate) const fn has(&self, kinds: Kinds) -> bool {
        self.kinds & kinds != 0
    }

    const fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    const fn is_empty(&self) -> bool {
        self.kinds == 0 && self.flags == 0
    }

    fn set(&mut self, flag: u8, on: bool) {
        self.flags = if on {
            self.flags | flag
        } else {
            self.flags & !flag
        };
    }

    /// Adds one attribute. One of a kind the list already has replaces it.
    fn add(&mut self, module: &Module, text: &str) {
        if text.starts_with('"') {
            self.flags |= Self::STRINGS;
            if let Some((name, value)) = split_string_attribute(text) {
                match string_rule(name) {
                    Some(StringRule::Bool) if !bool_ok(value) => self.flags |= Self::BAD_BOOL,
                    Some(StringRule::Value) if !string_value_ok(name, value) => {
                        self.flags |= Self::FN_STRINGS;
                    }
                    Some(StringRule::Related) => self.flags |= Self::FN_STRINGS,
                    _ => {}
                }
            }
            return;
        }
        let Some(kind) = attribute_kind(attribute_name(text)) else {
            return;
        };
        let kind: Kinds = 1 << kind;
        const DETAILED: Kinds =
            SIZED_TYPES | RANGE | CAPTURES | MEMORY | ALLOCSIZE | ALLOCKIND | VSCALE_RANGE;
        if kind & DETAILED != 0 {
            match kind {
                RANGE => self.range_bits = range_width(text).unwrap_or(0),
                CAPTURES => self.set(Self::RET_CAPTURES, captures_ret_only(text)),
                MEMORY => self.set(Self::ARGMEM_NOT_WRITTEN, !writes_argmem(text)),
                ALLOCSIZE => {
                    self.allocsize = allocsize_params(text).unwrap_or((u32::MAX, None));
                }
                // `free` fails with some return types only.
                ALLOCKIND => {
                    let ok = parse_allockind(text)
                        .is_some_and(|mask| allockind_errors(mask, false).is_empty());
                    self.flags |= if ok { 0 } else { Self::FN_NUMBERS };
                }
                VSCALE_RANGE => {
                    if is_absent_vscale_range(text) {
                        return;
                    }
                    let ok = vscale_range(text).is_some_and(|(min, max)| {
                        min.is_power_of_two()
                            && max.is_none_or(|max| max.is_power_of_two() && min <= max)
                    });
                    self.flags |= if ok { 0 } else { Self::FN_NUMBERS };
                }
                // The type is registered under its own text.
                _ => {
                    self.sized_type = attribute_type(module, text);
                }
            }
        }
        self.kinds |= kind;
    }

    /// Adds a group's attributes, which replace the ones of the same kind.
    fn merge(&mut self, group: &Self) {
        const REPLACED: [(Kinds, u8); 2] = [
            (CAPTURES, AttrFacts::RET_CAPTURES),
            (MEMORY, AttrFacts::ARGMEM_NOT_WRITTEN),
        ];
        for (kind, flag) in REPLACED {
            if group.has(kind) {
                self.flags &= !flag;
            }
        }
        if self.flags & group.flags & Self::STRINGS != 0 {
            // One string may replace another: look at them all.
            self.flags |= Self::FN_STRINGS;
        }
        if group.has(SIZED_TYPES) {
            self.sized_type = group.sized_type;
        }
        if group.has(RANGE) {
            self.range_bits = group.range_bits;
        }
        if group.has(ALLOCSIZE) {
            self.allocsize = group.allocsize;
        }
        self.kinds |= group.kinds;
        self.flags |= group.flags;
    }
}

/// `N` of `range(iN ...)`.
fn range_width(text: &str) -> Option<u32> {
    text.strip_prefix("range(i")?
        .split([' ', ','])
        .next()?
        .parse()
        .ok()
}

/// The bounds of `range(iN lower, upper)`, up to 128 bits.
pub(crate) fn range_bounds(text: &str) -> Option<(i128, i128)> {
    let inner = text.strip_prefix("range(i")?.strip_suffix(')')?;
    let (lower, upper) = inner.split_once(' ')?.1.split_once(',')?;
    Some((lower.trim().parse().ok()?, upper.trim().parse().ok()?))
}

fn allocsize_params(text: &str) -> Option<(u32, Option<u32>)> {
    let (size, count) = parse_u32_pair(text, "allocsize")?;
    Some((size, count.filter(|count| *count != u32::MAX)))
}

/// `getVScaleRangeMin` and `getVScaleRangeMax`: no maximum when it is 0.
fn vscale_range(text: &str) -> Option<(u32, Option<u32>)> {
    let (min, max) = parse_u32_pair(text, "vscale_range")?;
    Some((min, Some(max.unwrap_or(min)).filter(|max| *max != 0)))
}

/// `isModSet(getModRef(IRMemLocation::ArgMem))`.
fn writes_argmem(text: &str) -> bool {
    parse_memory_attribute_parts(text)
        .is_none_or(|memory| memory.effects >> MEMORY_EFFECT_ARG & 2 != 0)
}

/// `capturesAnything(getRetComponents() & ~getOtherComponents())`.
fn captures_ret_only(text: &str) -> bool {
    parse_captures(text).is_some_and(|(other, ret)| ret & !other != 0)
}

fn group_number(text: &str) -> Option<u32> {
    text.strip_prefix('#')?.parse().ok()
}

/// A string attribute that some check reads.
#[derive(Clone)]
struct CheckedString {
    name: Rc<str>,
    /// Unescaped.
    value: Rc<str>,
    rule: StringRule,
    /// Whether the value passes the check for `StringRule::Bool` or `Value`.
    /// The value can be long, and many calls may share it.
    ok: bool,
}

/// The attributes of one list as C++ holds them: one of each kind, in order.
/// Strings that no check reads are left out, which bounds the size.
#[derive(Clone, Default)]
struct Effective {
    texts: Vec<(u8, Rc<str>)>,
    strings: Vec<CheckedString>,
}

impl Effective {
    fn add(&mut self, text: &str) {
        if text.starts_with('"') {
            let Some((name, value)) = split_string_attribute(text) else {
                return;
            };
            if let Some(rule) = string_rule(name) {
                let value = unescape_lexed_name(value);
                self.set_string(CheckedString {
                    ok: match rule {
                        StringRule::Bool => bool_ok(&value),
                        StringRule::Value => string_value_ok(name, &value),
                        StringRule::Related | StringRule::Operand => true,
                    },
                    name: name.into(),
                    value: value.into(),
                    rule,
                });
            }
        } else if let Some(kind) = attribute_kind(attribute_name(text))
            && !is_absent_vscale_range(text)
        {
            // A group writes `align=8`; C++ prints `align 8` outside one.
            let text = match text.strip_prefix("align=") {
                Some(value) => format!("align {value}").into(),
                None => match text.strip_prefix("alignstack=") {
                    Some(value) => format!("alignstack({value})").into(),
                    None => text.into(),
                },
            };
            self.set_text(kind, text);
        }
    }

    fn set_text(&mut self, kind: u8, text: Rc<str>) {
        match self.texts.binary_search_by_key(&kind, |entry| entry.0) {
            Ok(at) => self.texts[at].1 = text,
            Err(at) => self.texts.insert(at, (kind, text)),
        }
    }

    fn set_string(&mut self, string: CheckedString) {
        match self
            .strings
            .binary_search_by(|entry| entry.name.cmp(&string.name))
        {
            Ok(at) => self.strings[at] = string,
            Err(at) => self.strings.insert(at, string),
        }
    }

    fn merge(&mut self, group: &Self) {
        for (kind, text) in &group.texts {
            self.set_text(*kind, text.clone());
        }
        for string in &group.strings {
            self.set_string(string.clone());
        }
    }

    /// The text of the first attribute, in C++'s order, of the given kinds.
    fn first(&self, kinds: Kinds) -> Option<&str> {
        self.texts
            .iter()
            .find(|(kind, _)| kinds >> kind & 1 != 0)
            .map(|(_, text)| &**text)
    }

    fn string(&self, name: &str) -> Option<&str> {
        self.strings
            .iter()
            .find(|string| &*string.name == name)
            .map(|string| &*string.value)
    }

    /// The value of the string attribute `name` when it fails its check.
    fn invalid(&self, name: &str) -> Option<&str> {
        self.strings
            .iter()
            .find(|string| !string.ok && &*string.name == name)
            .map(|string| &*string.value)
    }
}

/// Attribute lists with more attributes than `LONG_LIST`, or with one of more
/// than `LONG_TEXT` bytes, are kept by address: many calls may share one, and
/// reading it for each of them would not be linear. In text every call has a
/// list of its own, so `LONG_TEXT` is well above the type names of C++.
const LONG_LIST: usize = 8;
const LONG_TEXT: usize = 1024;

fn is_long_list(attrs: &[Attribute]) -> bool {
    attrs.len() > LONG_LIST || attrs.iter().any(|attr| attr.0.len() > LONG_TEXT)
}

const RECENT_LISTS: usize = 32;

/// The address and the length of an attribute list, which name it for as
/// long as the module is borrowed.
type ListKey = (usize, usize);

fn list_key(attrs: &[Attribute]) -> ListKey {
    (attrs.as_ptr() as usize, attrs.len())
}

/// An attribute that changes how an argument is passed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AbiAttribute {
    kind: u8,
    ty: Option<TypeId>,
    /// The attribute itself, unless it has a type.
    text: Option<Rc<str>>,
}

/// The parameters of a function with a `musttail` call.
pub(crate) struct CallerAbi {
    pub(crate) params: Vec<Vec<AbiAttribute>>,
    /// The last parameter with such an attribute.
    pub(crate) last: Option<usize>,
    /// What `refused_by_tail_cc` says about each parameter with an error.
    pub(crate) refused: Vec<&'static str>,
}

/// `Verifier::verifyTailCCMustTailAttrs`: the first attribute that has no
/// place in a `musttail` call with `tailcc` or `swifttailcc`.
pub(crate) fn refused_by_tail_cc(attrs: &[AbiAttribute]) -> Option<&'static str> {
    const REFUSED: [(Kinds, &str); 5] = [
        (INALLOCA, "inalloca"),
        (INREG, "inreg"),
        (SWIFTERROR, "swifterror"),
        (PREALLOCATED, "preallocated"),
        (BYREF, "byref"),
    ];
    let present = attrs.iter().fold(0, |set, attr| set | 1 << attr.kind);
    REFUSED
        .iter()
        .find(|(kind, _)| kind & present != 0)
        .map(|(_, name)| *name)
}

/// What a call may do to each kind of memory: the arguments, inaccessible
/// memory, other memory, `errno` and the two kinds for targets.
#[derive(Clone, Copy)]
pub(crate) struct CallMemory([u8; 6]);

impl CallMemory {
    const READ: u8 = 1;
    const WRITE: u8 = 2;
    const ALL: Self = Self([Self::READ | Self::WRITE; 6]);

    fn add(&mut self, effect: u8) {
        for known in &mut self.0 {
            *known |= effect;
        }
    }

    pub(crate) fn accesses_any(self) -> bool {
        self.0.iter().any(|effect| *effect != 0)
    }

    /// Whether it writes, and accesses more than the memory of its arguments.
    pub(crate) fn reads_and_writes_all(self) -> bool {
        self.0.iter().any(|effect| effect & Self::WRITE != 0)
            && self.0[1..].iter().any(|effect| *effect != 0)
    }
}

/// The function that a call names.
pub(crate) fn called_function<'a>(module: &'a Module, data: &CallData) -> Option<&'a Function> {
    match data.callee.kind() {
        OperandKind::Function(id) => module.functions.try_get(id),
        _ => None,
    }
}

/// The type in an attribute such as `byval(T)`, registered under its text.
fn attribute_type(module: &Module, text: &str) -> Option<TypeId> {
    let (_, ty) = text.split_once('(')?;
    module.attribute_type(ty.strip_suffix(')')?)
}

/// Whether a call cannot pass a value of this type.
pub(crate) fn is_over_aligned(module: &Module, ty: TypeId) -> bool {
    module.is_sized_type(ty) && module.abi_alignment(ty) > MAXIMUM_ALIGNMENT
}

/// What the checks have found out about the module's attribute lists.
#[derive(Default)]
pub(crate) struct AttrCheckCache {
    groups: FastHashMap<u32, AttrFacts>,
    long_lists: FastHashMap<ListKey, AttrFacts>,
    /// The last two lists of each slot. With one, two lists that every call
    /// uses can put each other out, which depends on their addresses.
    recent: [[(ListKey, AttrFacts); 2]; RECENT_LISTS],
    effective_groups: FastHashMap<u32, Rc<Effective>>,
    effective_lists: FastHashMap<ListKey, Rc<Effective>>,
    types: TypeMeasures,
    /// `strip_in_bounds_offsets`, by function address and local.
    stripped: FastHashMap<(usize, LocalId), Operand>,
    /// The parameter attributes a function's callers have to look at.
    callee_params: FastHashMap<FuncId, Kinds>,
    /// Whether a function type has a return or parameter type with more than
    /// the maximum alignment, which a call cannot pass.
    over_aligned: FastHashMap<TypeId, bool>,
    /// The ABI attributes of the last function with a `musttail` call.
    must_tail_caller: Option<(FuncId, Rc<CallerAbi>)>,
    pub(crate) gc: GcChecks,
    /// What `visitGlobalValue` has found out about the metadata of functions.
    pub(crate) global_metadata: GlobalMetadataChecks,
    /// The module flag `require-logical-pointer`, looked up once.
    logical_pointer_flag: Option<Option<u128>>,
}

impl AttrCheckCache {
    /// Whether a call of a function type passes or returns a type with more
    /// than the maximum alignment.
    pub(crate) fn is_over_aligned(&mut self, module: &Module, ty: TypeId) -> bool {
        *self.over_aligned.entry(ty).or_insert_with(|| {
            let Type::Function { ret, params, .. } = module.types.get(ty) else {
                return false;
            };
            std::iter::once(ret)
                .chain(params)
                .any(|&ty| is_over_aligned(module, ty))
        })
    }

    /// Whether the module requires logical pointers: every alloca and
    /// `getelementptr` is then rejected.
    pub(crate) fn logical_pointer_required(&mut self, module: &Module) -> bool {
        let value = match self.logical_pointer_flag {
            Some(value) => value,
            None => {
                let value = module.module_flag_value(b"require-logical-pointer");
                self.logical_pointer_flag = Some(value);
                value
            }
        };
        value.is_some_and(|value| value != 0)
    }

    /// `CallBase::paramHasAttr`: an attribute of an argument, on the call or
    /// on the function that it calls.
    pub(crate) fn argument_has(
        &mut self,
        module: &Module,
        data: &CallData,
        index: usize,
        kind: Kinds,
    ) -> bool {
        let on_call = data.arg_attrs.get(index);
        on_call.is_some_and(|attrs| self.facts(module, attrs).has(kind))
            || called_function(module, data).is_some_and(|function| {
                index < function.param_count()
                    && self.facts(module, function.param_attrs(index)).has(kind)
            })
    }

    /// The first argument that has the attribute, on the call or else on the
    /// function that it calls (`CallBase::getArgOperandWithAttribute`).
    pub(crate) fn argument_with(
        &mut self,
        module: &Module,
        data: &CallData,
        kind: Kinds,
    ) -> Option<usize> {
        let mut on_call = data.arg_attrs.iter();
        let index = on_call.position(|attrs| self.facts(module, attrs).has(kind));
        index
            .or_else(|| {
                let function = called_function(module, data)?;
                (0..function.param_count())
                    .find(|&index| self.facts(module, function.param_attrs(index)).has(kind))
            })
            .filter(|index| *index < data.args.len())
    }

    /// The type that an attribute of an argument names, on the call or on the
    /// function that it calls.
    pub(crate) fn argument_type(
        &mut self,
        module: &Module,
        data: &CallData,
        index: usize,
        kind: Kinds,
    ) -> Option<TypeId> {
        let on_call = data.arg_attrs.get(index);
        if let Some(ty) = on_call.and_then(|attrs| self.type_of(module, attrs, kind)) {
            return Some(ty);
        }
        let function = called_function(module, data)?;
        (index < function.param_count())
            .then(|| self.type_of(module, function.param_attrs(index), kind))?
    }

    fn type_of(&mut self, module: &Module, attrs: &[Attribute], kind: Kinds) -> Option<TypeId> {
        if !self.facts(module, attrs).has(kind) {
            return None;
        }
        attribute_type(module, self.effective(module, attrs).first(kind)?)
    }

    /// `CallBase::getMemoryEffects`.
    pub(crate) fn call_memory(&mut self, module: &Module, data: &CallData) -> CallMemory {
        let mut memory = self.memory(module, &data.attrs);
        let Some(function) = called_function(module, data) else {
            return memory;
        };
        let mut called = self.memory(module, &function.attrs);
        // `llvm.assume` has bundles that are only assumptions.
        if module.name(function.name) != "llvm.assume" {
            for bundle in &data.operand_bundles {
                called.add(match bundle.tag.as_str() {
                    "ptrauth" | "kcfi" | "convergencectrl" | "deactivation-symbol" => 0,
                    "deopt" | "funclet" => CallMemory::READ,
                    _ => CallMemory::READ | CallMemory::WRITE,
                });
            }
        }
        for (effect, called) in memory.0.iter_mut().zip(called.0) {
            *effect &= called;
        }
        memory
    }

    fn memory(&mut self, module: &Module, attrs: &[Attribute]) -> CallMemory {
        if !self.facts(module, attrs).has(MEMORY) {
            return CallMemory::ALL;
        }
        let list = self.effective(module, attrs);
        let parsed = list.first(MEMORY).and_then(parse_memory_attribute_parts);
        parsed.map_or(CallMemory::ALL, |memory| {
            let other = memory.default_modref.unwrap_or(0);
            CallMemory([
                memory.effects >> MEMORY_EFFECT_ARG & 3,
                memory.effects >> MEMORY_EFFECT_INACCESSIBLE & 3,
                memory.effects >> MEMORY_EFFECT_OTHER & 3,
                memory.errno.unwrap_or(other),
                memory.target0,
                memory.target1,
            ])
        })
    }

    /// `getParameterABIAttributes`, with the kinds in order.
    pub(crate) fn abi_attributes(
        &mut self,
        module: &Module,
        attrs: &[Attribute],
    ) -> Vec<AbiAttribute> {
        const ALWAYS: Kinds = SRET
            | BYVAL
            | INALLOCA
            | INREG
            | ALIGNSTACK
            | SWIFTSELF
            | SWIFTASYNC
            | SWIFTERROR
            | PREALLOCATED
            | BYREF;
        let facts = self.facts(module, attrs);
        if !facts.has(ALWAYS) {
            return Vec::new();
        }
        let wanted = if facts.has(BYVAL | BYREF) {
            ALWAYS | ALIGN
        } else {
            ALWAYS
        };
        let list = self.effective(module, attrs);
        let wanted = list
            .texts
            .iter()
            .filter(|(kind, _)| wanted >> kind & 1 != 0);
        wanted
            .map(|(kind, text)| match attribute_type(module, text) {
                Some(ty) => AbiAttribute {
                    kind: *kind,
                    ty: Some(ty),
                    text: None,
                },
                None => AbiAttribute {
                    kind: *kind,
                    ty: None,
                    text: Some(text.clone()),
                },
            })
            .collect()
    }

    /// The ABI attributes of the parameters of a function with a `musttail`
    /// call.
    pub(crate) fn caller_abi(
        &mut self,
        module: &Module,
        id: FuncId,
        function: &Function,
    ) -> Rc<CallerAbi> {
        if let Some((known, abi)) = &self.must_tail_caller
            && *known == id
        {
            return Rc::clone(abi);
        }
        let params: Vec<_> = (0..function.param_count())
            .map(|index| self.abi_attributes(module, function.param_attrs(index)))
            .collect();
        let refused = params
            .iter()
            .filter_map(|attrs| refused_by_tail_cc(attrs))
            .take(MAX_CALL_ERRORS)
            .collect();
        let abi = Rc::new(CallerAbi {
            last: params.iter().rposition(|attrs| !attrs.is_empty()),
            params,
            refused,
        });
        self.must_tail_caller = Some((id, Rc::clone(&abi)));
        abi
    }

    /// The facts of a list.
    pub(crate) fn facts(&mut self, module: &Module, attrs: &[Attribute]) -> AttrFacts {
        match attrs {
            [] => return AttrFacts::default(),
            [attr] => {
                if let Some(number) = group_number(attr.0.trim()) {
                    return self.group_facts(module, number, 0);
                }
            }
            _ => {}
        }
        let key = list_key(attrs);
        // Lists are at least 8 bytes apart.
        let slot = (key.0 >> 3).wrapping_mul(0x9e37_79b1) >> 16 & (RECENT_LISTS - 1);
        let recent = &mut self.recent[slot];
        if recent[0].0 == key {
            return recent[0].1;
        }
        if recent[1].0 == key {
            recent.swap(0, 1);
            return recent[0].1;
        }
        let is_long = is_long_list(attrs);
        if is_long && let Some(facts) = self.long_lists.get(&key) {
            return *facts;
        }
        // LLParser merges the groups over the attributes written directly,
        // whatever their order.
        let mut facts = AttrFacts::default();
        let mut has_groups = false;
        for attr in attrs {
            let text = attr.0.trim();
            if text.starts_with('#') {
                has_groups = true;
            } else {
                facts.add(module, text);
            }
        }
        if has_groups {
            for attr in attrs {
                if let Some(number) = group_number(attr.0.trim()) {
                    facts.merge(&self.group_facts(module, number, 0));
                }
            }
        }
        if is_long {
            self.long_lists.insert(key, facts);
        }
        let recent = &mut self.recent[slot];
        recent[1] = recent[0];
        recent[0] = (key, facts);
        facts
    }

    fn group_facts(&mut self, module: &Module, number: u32, depth: usize) -> AttrFacts {
        if let Some(facts) = self.groups.get(&number) {
            return *facts;
        }
        let mut facts = AttrFacts::default();
        if let Some(Ok(parts)) = module.attr_group_parts(number) {
            for part in parts.clone().filter(|part| !part.starts_with('#')) {
                facts.add(module, part);
            }
            for inner in parts.filter_map(group_number).filter(|_| depth < 8) {
                facts.merge(&self.group_facts(module, inner, depth + 1));
            }
        }
        if depth == 0 {
            self.groups.insert(number, facts);
        }
        facts
    }

    fn effective(&mut self, module: &Module, attrs: &[Attribute]) -> Rc<Effective> {
        if let [attr] = attrs
            && let Some(number) = group_number(attr.0.trim())
        {
            return self.effective_group(module, number, 0);
        }
        let key = list_key(attrs);
        if let Some(list) = self.effective_lists.get(&key) {
            return list.clone();
        }
        let mut list = Effective::default();
        for attr in attrs {
            list.add(attr.0.trim());
        }
        for attr in attrs {
            if let Some(number) = group_number(attr.0.trim()) {
                list.merge(&self.effective_group(module, number, 0));
            }
        }
        // Few lists get here, and a short one can have a long value.
        let list = Rc::new(list);
        self.effective_lists.insert(key, list.clone());
        list
    }

    fn effective_group(&mut self, module: &Module, number: u32, depth: usize) -> Rc<Effective> {
        if let Some(list) = self.effective_groups.get(&number) {
            return list.clone();
        }
        let mut list = Effective::default();
        if let Some(Ok(parts)) = module.attr_group_parts(number) {
            for part in parts.clone().filter(|part| !part.starts_with('#')) {
                list.add(part);
            }
            for inner in parts.filter_map(group_number).filter(|_| depth < 8) {
                list.merge(&self.effective_group(module, inner, depth + 1));
            }
        }
        let list = Rc::new(list);
        if depth == 0 {
            self.effective_groups.insert(number, list.clone());
        }
        list
    }

    /// The kinds among `IMMARG | SWIFTERROR | PREALLOCATED | INALLOCA` that
    /// any parameter of `callee` has. Nearly no function has one.
    fn callee_params(&mut self, module: &Module, callee: FuncId, function: &Function) -> Kinds {
        if let Some(kinds) = self.callee_params.get(&callee) {
            return *kinds;
        }
        let mut kinds = 0;
        for index in 0..function.param_count() {
            kinds |= self.facts(module, function.param_attrs(index)).kinds;
        }
        let kinds = kinds & CALL_ARGUMENT_KINDS;
        self.callee_params.insert(callee, kinds);
        kinds
    }
}

/// Kinds that `visitCallBase` compares with the argument itself.
const CALL_ARGUMENT_KINDS: Kinds = IMMARG | SWIFTERROR | PREALLOCATED | INALLOCA;

/// The error of a `byval`, `byref`, `inalloca` or `preallocated` attribute
/// with the type `ty`, on a pointer.
fn sized_type_error(
    module: &Module,
    kind: Kinds,
    ty: TypeId,
    types: &mut TypeMeasures,
) -> Option<&'static str> {
    let [unsized_type, huge] = match kind {
        BYVAL => [
            "Attribute 'byval' does not support unsized types!",
            "huge 'byval' arguments are unsupported",
        ],
        BYREF => [
            "Attribute 'byref' does not support unsized types!",
            "huge 'byref' arguments are unsupported",
        ],
        INALLOCA => [
            "Attribute 'inalloca' does not support unsized types!",
            "huge 'inalloca' arguments are unsupported",
        ],
        _ => [
            "Attribute 'preallocated' does not support unsized types!",
            "huge 'preallocated' arguments are unsupported",
        ],
    };
    if !module.is_sized_type(ty) {
        return Some(unsized_type);
    }
    let measure = types.measure(module, ty);
    if kind == BYVAL && measure.non_local {
        Some("'byval' argument has illegal target extension type")
    } else if kind == BYVAL && module.is_scalable_type(ty) {
        Some("scalable 'byval' arguments are unsupported")
    } else {
        (measure.size >= 1 << 32).then_some(huge)
    }
}

#[derive(Clone, Copy, Default)]
struct TypeMeasure {
    /// `DataLayout::getTypeAllocSize`.
    size: u64,
    /// `Type::containsNonLocalTargetExtType`.
    non_local: bool,
}

/// The sized types measured so far. Many arguments share a few types, and
/// types share their elements, so each type is measured once, after them.
#[derive(Default)]
pub(crate) struct TypeMeasures {
    done: FastHashMap<TypeId, TypeMeasure>,
}

impl TypeMeasures {
    /// `DataLayout::getTypeAllocSize` of a sized type.
    pub(crate) fn alloc_size(&mut self, module: &Module, ty: TypeId) -> u64 {
        self.measure(module, ty).size
    }

    /// Measures a sized type, which cannot contain itself.
    fn measure(&mut self, module: &Module, ty: TypeId) -> TypeMeasure {
        if let Some(measure) = self.done.get(&ty) {
            return *measure;
        }
        let mut stack = vec![(ty, false)];
        while let Some((ty, elements_done)) = stack.pop() {
            if self.done.contains_key(&ty) {
                continue;
            }
            let elements = match module.types.get(ty) {
                Type::Array { elem, .. } => std::slice::from_ref(elem),
                Type::Struct { fields, .. } => fields.as_slice(),
                _ => &[],
            };
            if !elements_done && !elements.is_empty() {
                stack.push((ty, true));
                stack.extend(elements.iter().map(|&element| (element, false)));
                continue;
            }
            let mut measure = TypeMeasure {
                non_local: match module.types.get(ty) {
                    Type::Target { name, .. } => !target_type_can_be_local(name),
                    _ => elements
                        .iter()
                        .any(|element| self.done.get(element).is_some_and(|done| done.non_local)),
                },
                ..TypeMeasure::default()
            };
            measure.size = module.type_alloc_size(ty);
            self.done.insert(ty, measure);
        }
        self.done.get(&ty).copied().unwrap_or_default()
    }
}

/// `TargetExtType::CanBeLocal`, from `getTargetTypeInfo`.
fn target_type_can_be_local(name: &str) -> bool {
    match name {
        "spirv.IntegralConstant" | "spirv.Literal" | "spirv.Padding" | "dx.Padding" => false,
        "aarch64.svcount"
        | "riscv.vector.tuple"
        | "llvm.test.vectorelement"
        | "wasm.funcref"
        | "wasm.externref" => true,
        _ => name.starts_with("spirv.") || name.starts_with("dx."),
    }
}

/// `Type::canLosslesslyBitCastTo`, for the `returned` attribute. Vectors of
/// pointers have no primitive size in LLVM, so any two of them compare
/// equal; llvm-rs has no `x86_amx` type.
fn can_losslessly_bitcast(module: &Module, from: TypeId, to: TypeId) -> bool {
    if from == to {
        return true;
    }
    let size = |ty: TypeId| match module.types.get(ty) {
        Type::Void | Type::Function { .. } => None,
        Type::Vector {
            elem,
            len,
            scalable,
        } => Some(Some((
            u64::from(primitive_scalar_bits(module, *elem)) * u64::from(*len),
            *scalable,
        ))),
        _ => Some(None),
    };
    match (size(from), size(to)) {
        (Some(Some(from)), Some(Some(to))) => from == to,
        _ => false,
    }
}

/// `AttributeFuncs::isNoFPClassCompatibleType`.
fn is_floating_point(module: &Module, mut ty: TypeId) -> bool {
    match module.types.get(ty) {
        Type::Struct {
            fields, name: None, ..
        } => match fields.first() {
            Some(&first) if fields.iter().all(|field| *field == first) => ty = first,
            _ => return false,
        },
        _ => {
            while let Type::Array { elem, .. } = module.types.get(ty) {
                ty = *elem;
            }
        }
    }
    if let Type::Vector { elem, .. } = module.types.get(ty) {
        ty = *elem;
    }
    matches!(module.types.get(ty), Type::Float(_))
}

/// The kinds of `facts` that `AttributeFuncs::typeIncompatible` finds wrong
/// for a value of type `ty`.
fn incompatible_kinds(module: &Module, facts: &AttrFacts, ty: TypeId) -> Kinds {
    const ALLOCALIGN: Kinds = kinds(&["allocalign"]);
    const ALIGN: Kinds = kinds(&["align"]);
    const NOUNDEF: Kinds = kinds(&["noundef"]);
    let integer_width = |ty: &Type| match ty {
        Type::Int(bits) => Some(*bits),
        _ => None,
    };
    let (mut wrong, width) = match module.types.get(ty) {
        Type::Pointer(_) => (ALLOCALIGN | SIGNEXT | ZEROEXT, None),
        Type::Int(bits) => (POINTER_ONLY | ALIGN, Some(*bits)),
        Type::Byte(_) => (POINTER_ONLY | ALIGN | ALLOCALIGN, None),
        Type::Vector { elem, .. } => {
            let elem = module.types.get(*elem);
            let align = if matches!(elem, Type::Pointer(_)) {
                0
            } else {
                ALIGN
            };
            (
                POINTER_ONLY | ALLOCALIGN | SIGNEXT | ZEROEXT | align,
                integer_width(elem),
            )
        }
        other => (
            POINTER_ONLY
                | ALLOCALIGN
                | SIGNEXT
                | ZEROEXT
                | ALIGN
                | if other.is_void() { NOUNDEF } else { 0 },
            None,
        ),
    };
    if facts.has(RANGE) && width != Some(facts.range_bits) {
        wrong |= RANGE;
    }
    if facts.has(NOFPCLASS) && !is_floating_point(module, ty) {
        wrong |= NOFPCLASS;
    }
    facts.kinds & wrong
}

/// Drops attributes that a value's type does not allow, for the bitcode
/// reader: C++ removes what `AttributeFuncs::typeIncompatible` names, and the
/// `captures(ret: ...)` that older versions left where no pointer is
/// returned (`UpgradeFunctionAttributes`, `UpgradeRetOnlyCaptures`).
///
/// Lists are known by address. The filter keeps each list it replaces, so
/// that no later one takes its address.
#[derive(Default)]
pub struct AttributeFilter {
    checked: AttrCheckCache,
    replaced: FastHashMap<(ListKey, Kinds), [Arc<Vec<Attribute>>; 2]>,
}

impl AttributeFilter {
    /// The attributes to use for the return value `ret`, if not `attrs`.
    pub fn return_value(
        &mut self,
        module: &Module,
        attrs: &Arc<Vec<Attribute>>,
        ret: TypeId,
    ) -> Option<Arc<Vec<Attribute>>> {
        let facts = self.checked.facts(module, attrs);
        self.without(attrs, incompatible_kinds(module, &facts, ret))
    }

    /// The attributes to use for an argument of type `ty` of a function that
    /// returns `ret`, if not `attrs`.
    pub fn argument(
        &mut self,
        module: &Module,
        attrs: &Arc<Vec<Attribute>>,
        ty: TypeId,
        ret: TypeId,
    ) -> Option<Arc<Vec<Attribute>>> {
        let facts = self.checked.facts(module, attrs);
        let mut wrong = incompatible_kinds(module, &facts, ty);
        if facts.is(AttrFacts::RET_CAPTURES) && !matches!(module.types.get(ret), Type::Pointer(_)) {
            wrong |= CAPTURES;
        }
        self.without(attrs, wrong)
    }

    fn without(
        &mut self,
        attrs: &Arc<Vec<Attribute>>,
        kinds: Kinds,
    ) -> Option<Arc<Vec<Attribute>>> {
        if kinds == 0 {
            return None;
        }
        let [_, kept] = self
            .replaced
            .entry((list_key(attrs), kinds))
            .or_insert_with(|| {
                let kept = attrs
                    .iter()
                    .filter(|attr| {
                        attribute_kind(attribute_name(attr.0.trim()))
                            .is_none_or(|kind| kinds >> kind & 1 == 0)
                    })
                    .cloned()
                    .collect();
                [attrs.clone(), Arc::new(kept)]
            });
        Some(kept.clone())
    }
}

/// Where the errors of one function or call go. C++ prints the function or
/// the call after a message, unless the check names no value.
struct Report<'a> {
    errors: &'a mut Vec<VerifyError>,
    /// The function; for a call, the caller adds the instruction.
    function: Option<FuncId>,
}

impl Report<'_> {
    fn fail(&mut self, message: impl Into<String>) {
        let mut error = Error::verify(message);
        if let Some(function) = self.function {
            push_dumps(&mut error, &[Dump::Function(function)]);
        }
        self.errors.push(error);
    }

    /// `CheckFailed(message)` without a value.
    fn fail_alone(&mut self, message: impl Into<String>) {
        self.errors.push(without_dump(Error::verify(message)));
    }
}

/// `Verifier::verifyAttributeTypes`.
fn verify_bool_strings(list: &Effective, report: &mut Report<'_>) {
    for string in &list.strings {
        if string.rule == StringRule::Bool && !string.ok {
            report.fail_alone(format!(
                "invalid value for '{}' attribute: {}",
                string.name, string.value
            ));
        }
    }
}

/// `Verifier::verifyParameterAttrs`, for an argument or a return value of
/// type `ty`.
///
/// The parser and the reader already refuse an `align` that is too large,
/// an `initializes` that is empty or out of order, and a `nofpclass` with
/// no class or an unknown one, which C++ checks here again.
fn verify_parameter_attrs(
    module: &Module,
    attrs: &[Attribute],
    facts: &AttrFacts,
    ty: TypeId,
    checked: &mut AttrCheckCache,
    report: &mut Report<'_>,
) {
    if facts.is_empty() {
        return;
    }
    let set = facts.kinds;
    let immarg_with_others =
        facts.has(IMMARG) && (set & !(IMMARG | RANGE) != 0 || facts.is(AttrFacts::STRINGS));
    let abi_conflict = abi_attributes_conflict(set);
    let conflict = PARAM_CONFLICTS
        .iter()
        .find(|(pair, _)| has_all(set, *pair))
        .map(|(_, message)| *message);
    let incompatible = incompatible_kinds(module, facts, ty);
    let misplaced = set & !PARAM_KINDS;
    let sized = set & SIZED_TYPES;
    if misplaced | incompatible | sized == 0
        && !immarg_with_others
        && !abi_conflict
        && conflict.is_none()
        && !facts.is(AttrFacts::BAD_BOOL)
    {
        return;
    }
    let mut texts = None;
    let mut text_of = |checked: &mut AttrCheckCache, kinds| {
        texts
            .get_or_insert_with(|| checked.effective(module, attrs))
            .first(kinds)
            .map(|text| printed_attribute(module, text))
            .unwrap_or_default()
    };
    if facts.is(AttrFacts::BAD_BOOL) {
        verify_bool_strings(&checked.effective(module, attrs), report);
    }
    if misplaced != 0 {
        let text = text_of(checked, misplaced);
        return report.fail(format!("Attribute '{text}' does not apply to parameters"));
    }
    if immarg_with_others {
        return report.fail(
            "Attribute 'immarg' is incompatible with other attributes except the 'range' \
             attribute",
        );
    }
    if abi_conflict {
        return report.fail(
            "Attributes 'byval', 'inalloca', 'preallocated', 'inreg', 'nest', 'byref', and \
             'sret' are incompatible!",
        );
    }
    if let Some(message) = conflict {
        return report.fail(message);
    }
    if incompatible != 0 {
        let text = text_of(checked, incompatible);
        return report.fail(format!("Attribute '{text}' applied to incompatible type!"));
    }
    // One at most, and on a pointer: anything else has failed by now.
    if let Some(ty) = facts.sized_type.filter(|_| sized != 0)
        && let Some(message) = sized_type_error(module, sized, ty, &mut checked.types)
    {
        report.fail(message);
    }
}

/// A function's or a call's type and attributes, as `verifyFunctionAttrs`
/// takes them.
struct Subject<'a, P> {
    ret: TypeId,
    ret_attrs: &'a [Attribute],
    /// The fixed parameters.
    params: P,
    /// The attributes of a call's other arguments.
    variadic: &'a [Arc<Vec<Attribute>>],
    varargs: bool,
    attrs: &'a [Attribute],
    is_intrinsic: bool,
    is_inline_asm: bool,
    /// The function; `None` for a call.
    function: Option<&'a Function>,
}

impl<'a, P> Subject<'a, P>
where
    P: ExactSizeIterator<Item = (&'a [Attribute], TypeId)> + Clone,
{
    /// The kinds of all parameters together.
    fn param_kinds(&self, module: &Module, checked: &mut AttrCheckCache) -> Kinds {
        self.params.clone().fold(0, |set, (attrs, _)| {
            set | checked.facts(module, attrs).kinds
        })
    }

    /// `Verifier::verifyFunctionAttrs`. Returns the kinds of all parameters.
    fn verify(
        &self,
        module: &Module,
        checked: &mut AttrCheckCache,
        report: &mut Report<'_>,
    ) -> Kinds {
        let ret_facts = checked.facts(module, self.ret_attrs);
        let misplaced = ret_facts.kinds & !RET_KINDS;
        if misplaced != 0 {
            let list = checked.effective(module, self.ret_attrs);
            report.fail(format!(
                "Attribute '{}' does not apply to function return values",
                printed_attribute(module, list.first(misplaced).unwrap_or(""))
            ));
            return self.param_kinds(module, checked);
        }
        verify_parameter_attrs(
            module,
            self.ret_attrs,
            &ret_facts,
            self.ret,
            checked,
            report,
        );
        let count = self.params.len();
        let mut seen = 0;
        for (index, (attrs, ty)) in self.params.clone().enumerate() {
            if attrs.is_empty() {
                continue;
            }
            let facts = checked.facts(module, attrs);
            let unexpected = if self.is_intrinsic || !facts.has(IMMARG | ELEMENTTYPE) {
                None
            } else if facts.has(IMMARG) {
                Some("immarg attribute only applies to intrinsics")
            } else {
                (!self.is_inline_asm).then_some(
                    "Attribute 'elementtype' can only be applied to intrinsics and inline asm.",
                )
            };
            if unexpected.is_none() {
                verify_parameter_attrs(module, attrs, &facts, ty, checked, report);
            }
            if let Some(message) = unexpected.or_else(|| {
                parameter_position_error(module, &facts, seen, (index, count), ty, self.ret)
            }) {
                report.fail(message);
                return self.param_kinds(module, checked);
            }
            seen |= facts.kinds;
        }
        if !self.attrs.is_empty() {
            let facts = checked.facts(module, self.attrs);
            // `hasAttrSomewhere`, which matters for `writable` only.
            let mut others = seen | ret_facts.kinds;
            if facts.is(AttrFacts::ARGMEM_NOT_WRITTEN) {
                for attrs in self.variadic {
                    others |= checked.facts(module, attrs).kinds;
                }
            }
            if fn_attrs_may_fail(&facts, others) {
                verify_fn_attrs(module, self, &facts, others, checked, report);
            }
        }
        seen
    }
}

/// The checks `verifyFunctionAttrs` makes on one parameter after
/// `verifyParameterAttrs`, given the kinds `seen` on the ones before it.
fn parameter_position_error(
    module: &Module,
    facts: &AttrFacts,
    seen: Kinds,
    (index, count): (usize, usize),
    ty: TypeId,
    ret: TypeId,
) -> Option<&'static str> {
    const PLACED: Kinds = NEST | RETURNED | SRET | SWIFTSELF | SWIFTASYNC | SWIFTERROR | INALLOCA;
    if !facts.has(PLACED) && !facts.is(AttrFacts::RET_CAPTURES) {
        return None;
    }
    let twice = |kind| facts.has(kind) && seen & kind != 0;
    if twice(NEST) {
        Some("More than one parameter has attribute nest!")
    } else if twice(RETURNED) {
        Some("More than one parameter has attribute returned!")
    } else if facts.has(RETURNED) && !can_losslessly_bitcast(module, ty, ret) {
        Some("Incompatible argument and return types for 'returned' attribute")
    } else if twice(SRET) {
        Some("Cannot have multiple 'sret' parameters!")
    } else if facts.has(SRET) && index > 1 {
        Some("Attribute 'sret' is not on first or second parameter!")
    } else if twice(SWIFTSELF) {
        Some("Cannot have multiple 'swiftself' parameters!")
    } else if twice(SWIFTASYNC) {
        Some("Cannot have multiple 'swiftasync' parameters!")
    } else if twice(SWIFTERROR) {
        Some("Cannot have multiple 'swifterror' parameters!")
    } else if facts.has(INALLOCA) && index + 1 != count {
        Some("inalloca isn't on the last parameter!")
    } else if facts.is(AttrFacts::RET_CAPTURES)
        && !matches!(module.types.get(ret), Type::Pointer(_))
    {
        Some("Attribute 'captures(ret: ...)' requires a pointer return type")
    } else {
        None
    }
}

/// Whether any check of `verify_fn_attrs` can fail.
fn fn_attrs_may_fail(facts: &AttrFacts, others: Kinds) -> bool {
    /// Each of these can fail only together with another one.
    const PAIRED: Kinds =
        ALWAYSINLINE | OPTNONE | OPTDEBUG | SANITIZE_REALTIME_BLOCKING | SANITIZE_CONCURRENCY | HOT;
    facts.has(!FN_KINDS | JUMPTABLE | ALLOCSIZE | ALLOCKIND)
        || facts.has(PAIRED)
            && (has_all(facts.kinds, HOT | COLD)
                || FN_CONFLICTS
                    .iter()
                    .any(|(pair, _)| has_all(facts.kinds, *pair)))
        || facts.is(AttrFacts::BAD_BOOL | AttrFacts::FN_STRINGS | AttrFacts::FN_NUMBERS)
        || others & WRITABLE != 0 && facts.is(AttrFacts::ARGMEM_NOT_WRITTEN)
}

/// The part of `Verifier::verifyFunctionAttrs` after the parameters, for the
/// attributes in `facts`; `others` are the kinds on parameters and return.
///
/// Not checked: the mangled names of `vector-function-abi-variant`, and the
/// uses of a function with `oracle-function`.
fn verify_fn_attrs<'a, P>(
    module: &Module,
    subject: &Subject<'a, P>,
    facts: &AttrFacts,
    others: Kinds,
    checked: &mut AttrCheckCache,
    report: &mut Report<'_>,
) where
    P: ExactSizeIterator<Item = (&'a [Attribute], TypeId)> + Clone,
{
    let list = checked.effective(module, subject.attrs);
    let has = |name: &str| list.string(name).is_some();
    verify_bool_strings(&list, report);
    let misplaced = facts.kinds & !FN_KINDS;
    if misplaced != 0 {
        let text = printed_attribute(module, list.first(misplaced).unwrap_or(""));
        return report.fail(format!("Attribute '{text}' does not apply to functions!"));
    }
    if let Some((_, message)) = FN_CONFLICTS
        .iter()
        .find(|(pair, _)| has_all(facts.kinds, *pair))
    {
        return report.fail(*message);
    }
    if others & WRITABLE != 0 && facts.is(AttrFacts::ARGMEM_NOT_WRITTEN) {
        return report
            .fail("Attribute writable and memory without argmem: write are incompatible!");
    }
    if has("aarch64_pstate_sm_enabled") && has("aarch64_pstate_sm_compatible") {
        return report.fail(
            "Attributes 'aarch64_pstate_sm_enabled and aarch64_pstate_sm_compatible' are \
             incompatible!",
        );
    }
    let count = |names: [&str; 6]| names.into_iter().filter(|name| has(name)).count();
    if count([
        "aarch64_new_za",
        "aarch64_in_za",
        "aarch64_inout_za",
        "aarch64_out_za",
        "aarch64_preserves_za",
        "aarch64_za_state_agnostic",
    ]) > 1
    {
        return report.fail(
            "Attributes 'aarch64_new_za', 'aarch64_in_za', 'aarch64_out_za', \
             'aarch64_inout_za', 'aarch64_preserves_za' and 'aarch64_za_state_agnostic' are \
             mutually exclusive",
        );
    }
    if count([
        "aarch64_new_zt0",
        "aarch64_in_zt0",
        "aarch64_inout_zt0",
        "aarch64_out_zt0",
        "aarch64_preserves_zt0",
        "aarch64_za_state_agnostic",
    ]) > 1
    {
        return report.fail(
            "Attributes 'aarch64_new_zt0', 'aarch64_in_zt0', 'aarch64_out_zt0', \
             'aarch64_inout_zt0', 'aarch64_preserves_zt0' and 'aarch64_za_state_agnostic' are \
             mutually exclusive",
        );
    }
    // C++ asserts on a call with `jumptable`.
    if facts.has(JUMPTABLE)
        && subject
            .function
            .is_some_and(|function| !function.unnamed_addr)
    {
        return report.fail("Attribute 'jumptable' requires 'unnamed_addr'");
    }
    if facts.has(ALLOCSIZE) {
        let (size, elements) = facts.allocsize;
        for (name, index) in [
            ("element size", Some(size)),
            ("number of elements", elements),
        ] {
            let Some(index) = index else { continue };
            match subject.params.clone().nth(index as usize) {
                None => {
                    return report.fail(format!("'allocsize' {name} argument is out of bounds"));
                }
                Some((_, ty)) if !matches!(module.types.get(ty), Type::Int(_)) => {
                    return report.fail(format!(
                        "'allocsize' {name} argument must refer to an integer parameter"
                    ));
                }
                _ => {}
            }
        }
    }
    if let Some(mask) = list.first(ALLOCKIND).and_then(parse_allockind) {
        let void_or_int = matches!(module.types.get(subject.ret), Type::Void | Type::Int(_));
        for message in allockind_errors(mask, void_or_int) {
            report.fail_alone(message);
        }
    }
    if let Some(name) = list.string("alloc-variant-zeroed")
        && let Some(message) = alloc_variant_error(module, subject, name, &list, checked)
    {
        return report.fail_alone(message);
    }
    if let Some((min, max)) = list.first(VSCALE_RANGE).and_then(vscale_range) {
        if min == 0 {
            report.fail("'vscale_range' minimum must be greater than 0");
        } else if !min.is_power_of_two() {
            report.fail("'vscale_range' minimum must be power-of-two value");
        }
        if max.is_some_and(|max| min > max) {
            report.fail("'vscale_range' minimum cannot be greater than maximum");
        } else if max.is_some_and(|max| !max.is_power_of_two()) {
            report.fail("'vscale_range' maximum must be power-of-two value");
        }
    }
    let invalid = |name: &str| list.invalid(name);
    if let Some(value) = invalid("frame-pointer") {
        report.fail(format!(
            "invalid value for 'frame-pointer' attribute: {value}"
        ));
    }
    if let Some(value) = list.string("align-loops") {
        match parse_alignment(value) {
            Some(n) if n.is_power_of_two() && n <= 1 << 32 => {}
            Some(n) if n.is_power_of_two() => report.fail(format!(
                "\"align-loops\" is larger than the implementation defined limit: {value}"
            )),
            _ => report.fail(format!("\"align-loops\" must be a power of two: {value}")),
        }
    }
    let takes_unsigned = |name: &str, report: &mut Report<'_>| {
        if let Some(value) = invalid(name) {
            report.fail(format!("\"{name}\" takes an unsigned integer: {value}"));
        }
    };
    takes_unsigned("tail-pad-to-size", report);
    takes_unsigned("tail-pad-value", report);
    takes_unsigned("patchable-function-prefix", report);
    takes_unsigned("patchable-function-entry", report);
    if invalid("patchable-function-entry-section").is_some() {
        return report.fail_alone("\"patchable-function-entry-section\" must not be empty");
    }
    takes_unsigned("warn-stack-size", report);
    takes_unsigned("unsafe-stack-size", report);
    takes_unsigned("nvvm.abi_preserve", report);
    takes_unsigned("nvvm.abi_preserve_control", report);
    if let Some(value) = invalid("sign-return-address") {
        report.fail(format!(
            "invalid value for 'sign-return-address' attribute: {value}"
        ));
    }
    if let Some(value) = list.string("sign-return-address-key") {
        if !matches!(value, "a_key" | "b_key") {
            report.fail(format!(
                "invalid value for 'sign-return-address-key' attribute: {value}"
            ));
        }
        if !has("sign-return-address") {
            report.fail_alone("'sign-return-address-key' present without `sign-return-address`");
        }
    }
    if let Some(value) = list.string("sign-return-address-harden") {
        if !matches!(value, "load-return-address" | "none") {
            report.fail(format!(
                "invalid value for 'sign-return-address-harden' attribute: {value}"
            ));
        }
        if !has("sign-return-address") && !has("ptrauth-returns") {
            report.fail_alone(
                "'sign-return-address-harden' present without 'sign-return-address' or \
                 'ptrauth-returns'",
            );
        }
    }
    for name in [
        "branch-target-enforcement",
        "branch-protection-pauth-lr",
        "guarded-control-stack",
    ] {
        if let Some(value) = invalid(name) {
            report.fail(format!("invalid value for '{name}' attribute: {value}"));
        }
    }
    if let Some(value) = list.string("modular-format") {
        let params = subject.params.len() + usize::from(subject.varargs);
        if let Some(message) = modular_format_error(value, params) {
            return report.fail(message);
        }
    }
    if let Some(value) = invalid("target-features") {
        for feature in value.split(',') {
            if feature.is_empty() {
                report.fail_alone("target-features attribute should not contain an empty string");
            } else if !feature.starts_with(['+', '-']) {
                return report.fail(format!(
                    "target feature '{feature}' must start with a '+' or '-'"
                ));
            }
        }
    }
    if has_all(facts.kinds, HOT | COLD) {
        return report.fail_alone("Attributes 'hot' and 'cold' are incompatible");
    }
    for name in ["mnop-mcount", "mrecord-mcount"] {
        if has(name) && list.string("fentry-call") != Some("true") {
            return report.fail_alone(format!("{name} only supported with fentry-call"));
        }
    }
    if has("oracle-function")
        && let Some(message) = oracle_function_error(module, subject, facts, &list)
    {
        report.fail(message);
    }
}

/// The checks of `alloc-variant-zeroed`, which names another function.
fn alloc_variant_error<'a, P>(
    module: &Module,
    subject: &Subject<'a, P>,
    name: &str,
    list: &Effective,
    checked: &mut AttrCheckCache,
) -> Option<&'static str>
where
    P: ExactSizeIterator<Item = (&'a [Attribute], TypeId)> + Clone,
{
    if name.is_empty() {
        return Some("'alloc-variant-zeroed' must not be empty");
    }
    let variant = module
        .interner
        .get(name)
        .and_then(|name| module.function_named(name))
        .map(|id| &module.functions[id])?;
    let variant_list = checked.effective(module, &variant.attrs);
    if let Some(family) = list.string("alloc-family")
        && variant_list.string("alloc-family") != Some(family)
    {
        return Some(
            "'alloc-variant-zeroed' must name a function belonging to the same 'alloc-family'",
        );
    }
    if variant_list
        .first(ALLOCKIND)
        .and_then(parse_allockind)
        .is_none_or(|mask| mask & crate::attrs::ALLOCKIND_ZEROED == 0)
    {
        return Some("'alloc-variant-zeroed' must name a function with 'allockind(\"zeroed\")'");
    }
    let same_signature = match module.types.get(variant.ty) {
        Type::Function {
            ret,
            params,
            varargs,
        } => {
            *ret == subject.ret
                && *varargs == subject.varargs
                && params.len() == subject.params.len()
                && params
                    .iter()
                    .zip(subject.params.clone())
                    .all(|(param, (_, ty))| *param == ty)
        }
        _ => false,
    };
    if !same_signature {
        return Some("'alloc-variant-zeroed' must name a function with the same signature");
    }
    subject
        .function
        .is_some_and(|function| function.calling_conv != variant.calling_conv)
        .then_some("'alloc-variant-zeroed' must name a function with the same calling convention")
}

/// The checks of `modular-format`: a kind, the format string's index, the
/// first argument's index, and two names.
fn modular_format_error(value: &str, params: usize) -> Option<&'static str> {
    let args: Vec<&str> = value.split(',').collect();
    if args.len() < 5 {
        return Some("modular-format attribute requires at least 5 arguments");
    }
    let Some(format) = parse_unsigned(args[1]) else {
        return Some("modular-format attribute format string index is not an integer");
    };
    if format == 0 {
        return Some("modular-format attribute format string index must be greater than 0");
    }
    if format as usize > params {
        return Some("modular-format attribute format string index is out of bounds");
    }
    let Some(first) = parse_unsigned(args[2]) else {
        return Some("modular-format attribute first arg index is not an integer");
    };
    if first as usize > params {
        return Some("modular-format attribute first arg index is out of bounds");
    }
    if args[3].is_empty() {
        return Some(
            "modular-format attribute modular implementation function name cannot be empty",
        );
    }
    args[4]
        .is_empty()
        .then_some("modular-format attribute implementation name cannot be empty")
}

/// The checks of `oracle-function` on the function itself.
fn oracle_function_error<'a, P>(
    module: &Module,
    subject: &Subject<'a, P>,
    facts: &AttrFacts,
    list: &Effective,
) -> Option<&'static str> {
    let Some(function) = subject.function else {
        return Some("\"oracle-function\" attribute only applies to functions");
    };
    if !matches!(function.linkage, Linkage::Internal | Linkage::Private) {
        return Some("oracle function must have local linkage");
    }
    let reads_arguments_only = list
        .first(MEMORY)
        .and_then(parse_memory_attribute_parts)
        .is_some_and(|memory| {
            memory.effects & !(1 << MEMORY_EFFECT_ARG) == 0
                && memory.errno.unwrap_or(0) == 0
                && memory.target0 == 0
                && memory.target1 == 0
        });
    if !reads_arguments_only || !has_all(facts.kinds, NOUNWIND | NOSYNC | WILLRETURN) {
        return Some(
            "oracle function must be nounwind, nosync and willreturn, must not have side \
             effects and may only read memory through its arguments",
        );
    }
    if !matches!(module.types.get(subject.ret), Type::Int(64)) {
        return Some("oracle function must return i64");
    }
    subject
        .varargs
        .then_some("oracle function must have a fixed argument list")
}

/// The attribute checks of `Verifier::visitFunction`. Returns false when one
/// of them fails that ends `visitFunction`.
pub(crate) fn verify_function_attributes(
    module: &Module,
    id: FuncId,
    function: &Function,
    (ret, params, varargs): (TypeId, &[TypeId], bool),
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) -> bool {
    let mut report = Report {
        errors,
        function: Some(id),
    };
    // `hasStructRetAttr` looks at the first two parameters.
    if !module.types.get(ret).is_void()
        && (0..params.len().min(2))
            .any(|index| checked.facts(module, function.param_attrs(index)).has(SRET))
    {
        report.fail("Invalid struct return type!");
        return false;
    }
    let param_kinds = Subject {
        ret,
        ret_attrs: &function.ret_attrs,
        params: params
            .iter()
            .enumerate()
            .map(|(index, ty)| (function.param_attrs(index), *ty)),
        variadic: &[],
        varargs,
        attrs: &function.attrs,
        is_intrinsic: module.name(function.name).starts_with("llvm."),
        is_inline_asm: false,
        function: Some(function),
    }
    .verify(module, checked, &mut report);
    let facts = checked.facts(module, &function.attrs);
    if facts.has(BUILTIN) {
        report.fail("Attribute 'builtin' can only be applied to a callsite.");
        return false;
    }
    let ret_kinds = checked.facts(module, &function.ret_attrs).kinds;
    if (param_kinds | ret_kinds) & ELEMENTTYPE != 0 {
        report.fail("Attribute 'elementtype' can only be applied to a callsite.");
        return false;
    }
    let errors = report.errors.len();
    if facts.has(NAKED) {
        verify_naked(id, function, &mut report);
        if report.errors.len() > errors {
            return false;
        }
    }
    verify_calling_convention(
        module,
        function,
        (ret, params, varargs),
        checked,
        &mut report,
    );
    report.errors.len() == errors
}

/// The restrictions of a function's calling convention, from
/// `Verifier::visitFunction`.
fn verify_calling_convention(
    module: &Module,
    function: &Function,
    (ret, params, varargs): (TypeId, &[TypeId], bool),
    checked: &mut AttrCheckCache,
    report: &mut Report<'_>,
) {
    // The numbers of `CallingConv.h`.
    const FAST: u32 = 8;
    const COLD: u32 = 9;
    const TAIL: u32 = 18;
    const PTX_KERNEL: u32 = 71;
    const PTX_DEVICE: u32 = 72;
    const SPIR_KERNEL: u32 = 76;
    const INTEL_OCL_BI: u32 = 77;
    const X86_INTR: u32 = 83;
    const AMDGPU_VS: u32 = 87;
    const AMDGPU_CS: u32 = 90;
    const AMDGPU_KERNEL: u32 = 91;
    const AMDGPU_HS: u32 = 93;
    const AMDGPU_LS: u32 = 95;
    const AMDGPU_ES: u32 = 96;
    const AMDGPU_CS_CHAIN: u32 = 104;
    const AMDGPU_CS_CHAIN_PRESERVE: u32 = 105;
    const AMDGPU_GFX_WHOLE_WAVE: u32 = 124;

    let mut param_kinds = |index: usize| checked.facts(module, function.param_attrs(index)).kinds;
    match function.calling_conv {
        X86_INTR => {
            if !params.is_empty() && param_kinds(0) & BYVAL == 0 {
                report.fail("Calling convention parameter requires byval");
            }
            return;
        }
        kernel @ (AMDGPU_KERNEL
        | SPIR_KERNEL
        | AMDGPU_CS_CHAIN
        | AMDGPU_CS_CHAIN_PRESERVE
        | AMDGPU_VS..=AMDGPU_CS
        | AMDGPU_HS
        | AMDGPU_LS
        | AMDGPU_ES) => {
            let is_shader = matches!(
                kernel,
                AMDGPU_VS..=AMDGPU_CS | AMDGPU_HS | AMDGPU_LS | AMDGPU_ES
            );
            if !is_shader && !module.types.get(ret).is_void() {
                return report.fail("Calling convention requires void return type");
            }
            // `hasStructRetAttr` looks at the first two parameters.
            if (0..params.len().min(2)).any(|index| param_kinds(index) & SRET != 0) {
                return report.fail("Calling convention does not allow sret");
            }
            if kernel != SPIR_KERNEL {
                let stack = module.alloca_address_space();
                for (index, ty) in params.iter().enumerate() {
                    let kinds = param_kinds(index);
                    let refused = [
                        (BYVAL, "byval"),
                        (PREALLOCATED, "preallocated"),
                        (INALLOCA, "inalloca"),
                    ];
                    if let Some((_, name)) = refused.iter().find(|(kind, _)| kinds & kind != 0) {
                        return report.fail(format!("Calling convention disallows {name}"));
                    }
                    if kinds & BYREF != 0
                        && matches!(module.types.get(*ty), Type::Pointer(space) if *space == stack)
                    {
                        return report.fail("Calling convention disallows stack byref");
                    }
                }
            }
        }
        PTX_KERNEL => {
            let list = checked.effective(module, &function.attrs);
            for name in ["nvvm.abi_preserve", "nvvm.abi_preserve_control"] {
                if list.string(name).is_some() {
                    return report.fail(format!("'{name}' is not allowed on kernel functions"));
                }
            }
        }
        AMDGPU_GFX_WHOLE_WAVE => {
            let is_i1 = |ty: &TypeId| matches!(module.types.get(*ty), Type::Int(1));
            if !params.first().is_some_and(is_i1) {
                return report.fail("Calling convention requires first argument to be i1");
            }
            if param_kinds(0) & INREG != 0 {
                return report.fail("Calling convention requires first argument to not be inreg");
            }
        }
        FAST | COLD | TAIL | INTEL_OCL_BI | PTX_DEVICE => {}
        _ => return,
    }
    if varargs {
        report.fail("Calling convention does not support varargs or perfect forwarding!");
    }
}

/// A naked function does not use its arguments.
fn verify_naked(id: FuncId, function: &Function, report: &mut Report<'_>) {
    let mut first = None;
    for (_, inst) in function.insts.iter() {
        crate::module::for_each_operand(&inst.kind, |operand| {
            if let OperandKind::Local(local) = operand.kind()
                && function.local(local).is_param()
                && first.is_none_or(|first| local < first)
            {
                first = Some(local);
            }
        });
    }
    if let Some(local) = first {
        let mut error = Error::verify("cannot use argument of naked function");
        push_dumps(&mut error, &[Dump::Param(id, local)]);
        report.errors.push(error);
    }
}

/// The call of a call or an invoke, and what surrounds it.
pub(crate) struct Call<'a> {
    /// The function with the call in it.
    pub(crate) caller: &'a Function,
    pub(crate) data: &'a CallData,
    pub(crate) tail: TailKind,
}

/// The attribute checks of `Verifier::visitCallBase`. Returns false when a
/// check failed that ends the function in C++.
pub(crate) fn verify_call_attributes(
    module: &Module,
    call: &Call<'_>,
    checked: &mut AttrCheckCache,
    errors: &mut Vec<VerifyError>,
) -> bool {
    let data = call.data;
    let callee = match data.callee.kind() {
        OperandKind::Function(id) => module
            .functions
            .try_get(id)
            .map(|function| (id, function, module.name(function.name))),
        _ => None,
    };
    let is_intrinsic = callee.is_some_and(|(_, _, name)| name.starts_with("llvm."));
    let mut report = Report {
        errors,
        function: None,
    };
    if !data.attrs.is_empty() {
        let facts = checked.facts(module, &data.attrs);
        if facts.has(SPECULATABLE | PREALLOCATED | DENORMAL_FPENV) {
            if facts.has(SPECULATABLE)
                && !callee.is_some_and(|(_, function, _)| {
                    checked.facts(module, &function.attrs).has(SPECULATABLE)
                })
            {
                report.fail("speculatable attribute may not apply to call sites");
                return false;
            }
            if facts.has(PREALLOCATED)
                && !callee.is_some_and(|(_, _, name)| name == "llvm.call.preallocated.arg")
            {
                report.fail_alone(
                    "preallocated as a call site attribute can only be on \
                     llvm.call.preallocated.arg",
                );
                return false;
            }
            if facts.has(DENORMAL_FPENV) {
                report.fail("denormal_fpenv attribute may not apply to call sites");
                return false;
            }
        }
    }
    let arg_attrs = |index: usize| {
        data.arg_attrs
            .get(index)
            .map_or(&[][..], |attrs| attrs.as_slice())
    };
    let (fixed, varargs) = match module.types.get(data.fn_ty) {
        Type::Function {
            params,
            varargs: true,
            ..
        } => (params.len().min(data.args.len()), true),
        _ => (data.args.len(), false),
    };
    let is_inline_asm = matches!(
        data.callee.kind(),
        OperandKind::Const(callee) if matches!(
            module.constants.try_get(callee).map(|constant| &constant.kind),
            Some(ConstKind::InlineAsm(_))
        )
    );
    let mut seen = Subject {
        ret: data.ret_ty,
        ret_attrs: &data.ret_attrs,
        params: data.args[..fixed]
            .iter()
            .enumerate()
            .map(|(index, arg)| (arg_attrs(index), arg.ty)),
        variadic: data.arg_attrs.get(fixed..).unwrap_or(&[]),
        varargs,
        attrs: &data.attrs,
        is_intrinsic,
        is_inline_asm,
        function: None,
    }
    .verify(module, checked, &mut report);
    // `getCalledFunction`: a callee whose type is the call's.
    let called = callee.filter(|(_, function, _)| function.ty == data.fn_ty);
    let callee_kinds = called.map_or(0, |(id, function, _)| {
        checked.callee_params(module, id, function)
    });
    if (seen | callee_kinds) & CALL_ARGUMENT_KINDS != 0
        && !verify_argument_values(module, call, fixed, called, checked, &mut report)
    {
        return false;
    }
    if fixed == data.args.len() {
        return true;
    }
    // A statepoint's variadic arguments carry the wrapped call's sret.
    let is_statepoint = called.is_some_and(|(_, _, name)| {
        name.strip_prefix("llvm.experimental.gc.statepoint")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    });
    for (index, arg) in data.args.iter().enumerate().skip(fixed) {
        let attrs = arg_attrs(index);
        if attrs.is_empty() {
            continue;
        }
        let facts = checked.facts(module, attrs);
        verify_parameter_attrs(module, attrs, &facts, arg.ty, checked, &mut report);
        let message = if facts.has(NEST) && seen & NEST != 0 {
            "More than one parameter has attribute nest!"
        } else if facts.has(RETURNED) && seen & RETURNED != 0 {
            "More than one parameter has attribute returned!"
        } else if facts.has(RETURNED) && !can_losslessly_bitcast(module, arg.ty, data.ret_ty) {
            "Incompatible argument and return types for 'returned' attribute"
        } else if facts.has(SRET) && !is_statepoint {
            "Attribute 'sret' cannot be used for vararg call arguments!"
        } else if facts.has(INALLOCA) && index + 1 != data.args.len() {
            "inalloca isn't on the last argument!"
        } else {
            seen |= facts.kinds;
            continue;
        };
        report.fail(message);
        return false;
    }
    true
}

/// `Value::stripInBoundsOffsets`, without looking through calls that return
/// an argument. `known` has the result of every value passed on the way: many
/// calls may each take the next element of one long chain.
fn strip_in_bounds_offsets(
    caller: &Function,
    mut value: Operand,
    known: &mut FastHashMap<(usize, LocalId), Operand>,
) -> Operand {
    const IN_BOUNDS: u8 = 1;
    let function = std::ptr::from_ref(caller) as usize;
    let mut passed = Vec::new();
    // Each step goes to an operand; a cycle is broken IR.
    while passed.len() <= caller.insts.len()
        && let OperandKind::Local(local) = value.kind()
    {
        if let Some(base) = known.get(&(function, local)) {
            value = *base;
            break;
        }
        let Some(def) = caller
            .locals
            .get(local as usize)
            .and_then(|local| local.def())
        else {
            break;
        };
        let source = match &caller.insts[def].kind {
            InstKind::Gep { flags, ptr, .. } if flags & IN_BOUNDS != 0 => *ptr,
            InstKind::Cast {
                op: CastOp::BitCast | CastOp::AddrSpaceCast,
                value,
                ..
            } => *value,
            _ => break,
        };
        passed.push(local);
        value = source;
    }
    for local in passed {
        known.insert((function, local), value);
    }
    value
}

/// The checks `visitCallBase` makes on the arguments of the fixed parameters
/// with `inalloca`, `swifterror`, `immarg` or `preallocated`, on the call or
/// on the function it calls. Returns false after a failure.
fn verify_argument_values(
    module: &Module,
    call: &Call<'_>,
    fixed: usize,
    called: Option<(FuncId, &Function, &str)>,
    checked: &mut AttrCheckCache,
    report: &mut Report<'_>,
) -> bool {
    let data = call.data;
    // The instruction an argument comes from: its local, and what an
    // `alloca` is marked with.
    let alloca = |value: Operand| {
        let OperandKind::Local(local) = value.kind() else {
            return None;
        };
        let def = call.caller.locals.get(local as usize)?.def()?;
        match &call.caller.insts[def].kind {
            InstKind::Alloca {
                inalloca,
                swifterror,
                ..
            } => Some((local, *inalloca, *swifterror)),
            _ => None,
        }
    };
    let kinds_of = |checked: &mut AttrCheckCache, index: usize| {
        let on_call = data
            .arg_attrs
            .get(index)
            .map_or(0, |attrs| checked.facts(module, attrs).kinds);
        let on_callee = called.map_or(0, |(_, function, _)| {
            checked.facts(module, function.param_attrs(index)).kinds
        });
        (on_call, on_callee)
    };
    // `hasInAllocaArgument` looks at the last argument, the check at the
    // last fixed one.
    if let Some(last) = data.args.len().checked_sub(1) {
        let (on_call, on_callee) = kinds_of(checked, last);
        if (on_call | on_callee) & INALLOCA != 0
            && let Some(at) = fixed.checked_sub(1)
            && let Some((local, false, _)) = alloca(strip_in_bounds_offsets(
                call.caller,
                data.args[at],
                &mut checked.stripped,
            ))
        {
            report.errors.push(with_local_dump(
                Error::verify("inalloca argument for call has mismatched alloca"),
                local,
            ));
            return false;
        }
    }
    for (index, arg) in data.args[..fixed].iter().enumerate() {
        let (on_call, on_callee) = kinds_of(checked, index);
        let either = on_call | on_callee;
        if either & CALL_ARGUMENT_KINDS == 0 {
            continue;
        }
        if either & SWIFTERROR != 0 {
            match alloca(strip_in_bounds_offsets(
                call.caller,
                *arg,
                &mut checked.stripped,
            )) {
                // C++ goes to the next argument here.
                Some((_, _, true)) => continue,
                Some((local, _, false)) => {
                    report.errors.push(with_local_dump(
                        Error::verify("swifterror argument for call has mismatched alloca"),
                        local,
                    ));
                    return false;
                }
                None => {}
            }
            // The argument itself from here on, not what it is computed from.
            let error = match arg.kind() {
                OperandKind::Local(local) if call.caller.local(local).is_param() => {
                    let facts = checked.facts(module, call.caller.param_attrs(local as usize));
                    (!facts.has(SWIFTERROR)).then(|| {
                        with_local_dump(
                            Error::verify("swifterror argument for call has mismatched parameter"),
                            local,
                        )
                    })
                }
                kind => {
                    let error = Error::verify(
                        "swifterror argument should come from an alloca or parameter",
                    );
                    Some(match kind {
                        OperandKind::Local(local) => with_local_dump(error, local),
                        _ => with_arg_dump(error, index),
                    })
                }
            };
            if let Some(error) = error {
                report.errors.push(error);
                return false;
            }
        }
        if on_call & IMMARG != 0 && on_callee & IMMARG == 0 {
            report.errors.push(with_arg_dump(
                Error::verify("immarg may not apply only to call sites"),
                index,
            ));
            return false;
        }
        if either & IMMARG != 0
            && let Err(error) = verify_immarg(module, data, index, called, checked)
        {
            report.errors.push(error);
            return false;
        }
        if either & PREALLOCATED != 0 {
            let has_bundle = data
                .operand_bundles
                .iter()
                .any(|bundle| bundle.tag == "preallocated");
            if has_bundle == (call.tail == TailKind::MustTail) {
                report.errors.push(with_arg_dump(
                    Error::verify(
                        "preallocated operand either requires a preallocated bundle or the call \
                         to be musttail (but not both)",
                    ),
                    index,
                ));
                return false;
            }
        }
    }
    true
}

/// The checks of an `immarg` argument. Of `Intrinsic::isImmArgValueInRangeSet`,
/// only the AMDGPU prefetches are ported.
fn verify_immarg(
    module: &Module,
    data: &CallData,
    index: usize,
    called: Option<(FuncId, &Function, &str)>,
    checked: &mut AttrCheckCache,
) -> Result<(), VerifyError> {
    let arg = data.args[index];
    let immediate = matches!(module.types.get(arg.ty), Type::Int(_) | Type::Float(_))
        && matches!(arg.kind(), OperandKind::Const(id) if matches!(
            module.constant(id).kind,
            ConstKind::Int(_) | ConstKind::Float(_) | ConstKind::Float128(_)
        ));
    if !immediate {
        return Err(with_arg_dump(
            Error::verify("immarg operand has non-immediate parameter"),
            index,
        ));
    }
    if let Some(attrs) = data.arg_attrs.get(index)
        && checked.facts(module, attrs).has(RANGE)
    {
        return Err(Error::verify(
            "range for immarg cannot be specified at call-site",
        ));
    }
    if let Some((_, function, _)) = called
        && checked
            .facts(module, function.param_attrs(index))
            .has(RANGE)
        && let Some(value) = signed_constant_value(module, arg)
        && let Some((lower, upper)) = checked
            .effective(module, function.param_attrs(index))
            .first(RANGE)
            .and_then(range_bounds)
    {
        // LLParser takes equal bounds for the empty set only. A range wraps
        // when its bounds are not in order as unsigned numbers.
        let (from, to, at) = (lower as u128, upper as u128, value as u128);
        let inside = if from <= to {
            from <= at && at < to
        } else {
            at >= from || at < to
        };
        if !inside {
            let range = if lower == upper {
                "empty-set".to_string()
            } else {
                format!("[{lower},{upper})")
            };
            return Err(Error::verify(format!(
                "immarg value {value} for arg {index} out of range {range}"
            )));
        }
    }
    if index == 1
        && let Some((_, _, name)) = called
        && matches!(
            name,
            "llvm.amdgcn.flat.prefetch" | "llvm.amdgcn.global.prefetch"
        )
        && let Some(value) = signed_constant_value(module, arg)
        && !(0..64).contains(&value)
    {
        return Err(Error::verify(format!(
            "immarg value {value} for arg {index} out of range set"
        )));
    }
    Ok(())
}
