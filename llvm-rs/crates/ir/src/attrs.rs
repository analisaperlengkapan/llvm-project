//! Shared textual attribute semantics used by the parser, verifier, and
//! bitcode layer.

use core::cmp::Ordering;

/// Attribute::canUseAsFnAttr: the attribute's `FnAttr` property.
pub const FN_ATTR: u8 = 1;
/// Attribute::canUseAsParamAttr: the attribute's `ParamAttr` property.
pub const PARAM_ATTR: u8 = 2;
/// Attribute::canUseAsRetAttr: the attribute's `RetAttr` property.
pub const RET_ATTR: u8 = 4;

/// The attributes of `llvm/include/llvm/IR/Attributes.td` that have a keyword
/// (enum, type, int and constant-range attributes): the identifiers LLParser's
/// `tokenToAttribute` knows, with the places each may appear ([`FN_ATTR`],
/// [`PARAM_ATTR`], [`RET_ATTR`]). In the order of `Attribute::AttrKind`, which
/// is the order C++ keeps, prints and checks the attributes of a set in: an
/// index is an attribute's kind. `attributes_match_the_oracle` checks the
/// table against the file.
pub const ATTRIBUTES: &[(&str, u8)] = &[
    ("allocalign", PARAM_ATTR),
    ("allocptr", PARAM_ATTR),
    ("alwaysinline", FN_ATTR),
    ("alwaysuniform", FN_ATTR),
    ("builtin", FN_ATTR),
    ("cold", FN_ATTR),
    ("convergent", FN_ATTR),
    ("coro_only_destroy_when_complete", FN_ATTR),
    ("coro_elide_safe", FN_ATTR),
    ("dead_on_unwind", PARAM_ATTR),
    ("disable_sanitizer_instrumentation", FN_ATTR),
    ("flatten", FN_ATTR),
    ("fn_ret_thunk_extern", FN_ATTR),
    ("hot", FN_ATTR),
    ("hybrid_patchable", FN_ATTR),
    ("immarg", PARAM_ATTR),
    ("inreg", PARAM_ATTR | RET_ATTR),
    ("inlinehint", FN_ATTR),
    ("jumptable", FN_ATTR),
    ("likely_module_local", FN_ATTR),
    ("minsize", FN_ATTR),
    ("mustprogress", FN_ATTR),
    ("naked", FN_ATTR),
    ("nest", PARAM_ATTR),
    ("noalias", PARAM_ATTR | RET_ATTR),
    ("nobuiltin", FN_ATTR),
    ("nocallback", FN_ATTR),
    ("nocf_check", FN_ATTR),
    ("nocreateundeforpoison", FN_ATTR),
    ("nodivergencesource", FN_ATTR),
    ("noduplicate", FN_ATTR),
    ("noext", PARAM_ATTR | RET_ATTR),
    ("nofree", FN_ATTR | PARAM_ATTR),
    ("nofreeobj", PARAM_ATTR | RET_ATTR),
    ("noipa", FN_ATTR),
    ("noimplicitfloat", FN_ATTR),
    ("noinline", FN_ATTR),
    ("nomerge", FN_ATTR),
    ("nooutline", FN_ATTR),
    ("noprofile", FN_ATTR),
    ("norecurse", FN_ATTR),
    ("noredzone", FN_ATTR),
    ("noreturn", FN_ATTR),
    ("nosanitize_bounds", FN_ATTR),
    ("nosanitize_coverage", FN_ATTR),
    ("nosync", FN_ATTR),
    ("noundef", PARAM_ATTR | RET_ATTR),
    ("nounwind", FN_ATTR),
    ("nonlazybind", FN_ATTR),
    ("nonnull", PARAM_ATTR | RET_ATTR),
    ("null_pointer_is_valid", FN_ATTR),
    ("optforfuzzing", FN_ATTR),
    ("optdebug", FN_ATTR),
    ("optsize", FN_ATTR),
    ("optnone", FN_ATTR),
    ("presplitcoroutine", FN_ATTR),
    ("readnone", PARAM_ATTR),
    ("readonly", PARAM_ATTR),
    ("returned", PARAM_ATTR),
    ("returns_twice", FN_ATTR),
    ("signext", PARAM_ATTR | RET_ATTR),
    ("safestack", FN_ATTR),
    ("sanitize_address", FN_ATTR),
    ("sanitize_alloc_token", FN_ATTR),
    ("sanitize_concurrency", FN_ATTR),
    ("sanitize_hwaddress", FN_ATTR),
    ("sanitize_memtag", FN_ATTR),
    ("sanitize_memory", FN_ATTR),
    ("sanitize_numerical_stability", FN_ATTR),
    ("sanitize_realtime", FN_ATTR),
    ("sanitize_realtime_blocking", FN_ATTR),
    ("sanitize_thread", FN_ATTR),
    ("sanitize_type", FN_ATTR),
    ("shadowcallstack", FN_ATTR),
    ("skipprofile", FN_ATTR),
    ("speculatable", FN_ATTR),
    ("speculative_load_hardening", FN_ATTR),
    ("ssp", FN_ATTR),
    ("sspreq", FN_ATTR),
    ("sspstrong", FN_ATTR),
    ("strictfp", FN_ATTR),
    ("swiftasync", PARAM_ATTR),
    ("swifterror", PARAM_ATTR),
    ("swiftself", PARAM_ATTR),
    ("willreturn", FN_ATTR),
    ("writable", PARAM_ATTR),
    ("writeonly", PARAM_ATTR),
    ("zeroext", PARAM_ATTR | RET_ATTR),
    ("byref", PARAM_ATTR),
    ("byval", PARAM_ATTR),
    ("elementtype", PARAM_ATTR | RET_ATTR),
    ("inalloca", PARAM_ATTR),
    ("preallocated", FN_ATTR | PARAM_ATTR),
    ("sret", PARAM_ATTR),
    ("align", PARAM_ATTR | RET_ATTR),
    ("allockind", FN_ATTR),
    ("allocsize", FN_ATTR),
    ("captures", PARAM_ATTR),
    ("dead_on_return", PARAM_ATTR),
    ("denormal_fpenv", FN_ATTR),
    ("dereferenceable", PARAM_ATTR | RET_ATTR),
    ("dereferenceable_or_null", PARAM_ATTR | RET_ATTR),
    ("memory", FN_ATTR),
    ("nofpclass", PARAM_ATTR | RET_ATTR),
    ("alignstack", FN_ATTR | PARAM_ATTR | RET_ATTR),
    ("uwtable", FN_ATTR),
    ("vscale_range", FN_ATTR),
    ("range", PARAM_ATTR | RET_ATTR),
    ("initializes", PARAM_ATTR),
];

/// Keywords that LLParser's `upgradeMemoryAttr` turns into `memory(...)`:
/// [`upgrade_memory_keywords`].
pub const LEGACY_MEMORY_KEYWORDS: &[&str] = &[
    "argmemonly",
    "inaccessiblemem_or_argmemonly",
    "inaccessiblememonly",
    "readnone",
    "readonly",
    "writeonly",
];

/// Whether LLParser accepts `name` as an attribute keyword.
pub fn is_attribute_keyword(name: &str) -> bool {
    attribute_positions(name).is_some() || LEGACY_MEMORY_KEYWORDS.contains(&name)
}

/// The kind of the attribute keyword `name`: its index in [`ATTRIBUTES`], or
/// `None` when LLParser's `tokenToAttribute` does not know it.
pub fn attribute_kind(name: &str) -> Option<u8> {
    // Asked once per attribute that is read, printed or checked, so a hash
    // lookup instead of a search over 109 strings.
    static KINDS: std::sync::LazyLock<llvm_rust_support::FastHashMap<&'static str, u8>> =
        std::sync::LazyLock::new(|| {
            (0u8..)
                .zip(ATTRIBUTES)
                .map(|(kind, (name, _))| (*name, kind))
                .collect()
        });
    KINDS.get(name).copied()
}

/// The places ([`FN_ATTR`], [`PARAM_ATTR`], [`RET_ATTR`]) where the
/// attribute keyword `name` may appear, or `None` for any other word.
pub fn attribute_positions(name: &str) -> Option<u8> {
    attribute_kind(name).map(|kind| ATTRIBUTES[usize::from(kind)].1)
}

/// The keyword of an attribute's text: `align` of `align 8`, `sret` of
/// `sret(i32)`.
pub fn attribute_name(text: &str) -> &str {
    let end = text
        .bytes()
        .position(|byte| matches!(byte, b'(' | b' ' | b'='))
        .unwrap_or(text.len());
    &text[..end]
}

/// LLParser's `upgradeMemoryAttr`, at the end of a function attribute list:
/// the keywords of [`LEGACY_MEMORY_KEYWORDS`] become one `memory(...)`, which
/// replaces one written out.
pub fn upgrade_memory_keywords(attrs: &mut Vec<crate::inst::Attribute>) {
    // The accesses that are left, and to which memory.
    const READ: u8 = 1;
    const WRITE: u8 = 2;
    const ARGMEM: u8 = 1;
    const INACCESSIBLE: u8 = 2;
    const OTHER: u8 = 4;
    let effects = |text: &str| {
        Some(match text {
            "readnone" => (0, 0),
            "readonly" => (READ, ARGMEM | INACCESSIBLE | OTHER),
            "writeonly" => (WRITE, ARGMEM | INACCESSIBLE | OTHER),
            "argmemonly" => (READ | WRITE, ARGMEM),
            "inaccessiblememonly" => (READ | WRITE, INACCESSIBLE),
            "inaccessiblemem_or_argmemonly" => (READ | WRITE, ARGMEM | INACCESSIBLE),
            _ => return None,
        })
    };
    if attrs.iter().all(|attr| effects(&attr.0).is_none()) {
        return;
    }
    let mut access = READ | WRITE;
    let mut places = ARGMEM | INACCESSIBLE | OTHER;
    attrs.retain(|attr| match effects(&attr.0) {
        Some((attr_access, attr_places)) => {
            access &= attr_access;
            places &= attr_places;
            false
        }
        None => !attr.0.starts_with("memory("),
    });
    let access = match access {
        0 => "none",
        READ => "read",
        WRITE => "write",
        _ => "readwrite",
    };
    let text = if access == "none" || places == 0 {
        "memory(none)".to_string()
    } else if places & OTHER != 0 {
        format!("memory({access})")
    } else {
        let places: Vec<String> = [(ARGMEM, "argmem"), (INACCESSIBLE, "inaccessiblemem")]
            .into_iter()
            .filter(|(place, _)| places & place != 0)
            .map(|(_, name)| format!("{name}: {access}"))
            .collect();
        format!("memory({})", places.join(", "))
    };
    attrs.push(crate::inst::Attribute(text));
}

/// Orders the attributes of a set as `AttributeSetNode` keeps them, and keeps
/// the last one of each kind, as `AttrBuilder` does: keywords by kind, then
/// strings by name. A group reference is no attribute; a list with one is
/// left alone.
pub fn sort_attributes(attrs: &mut Vec<crate::inst::Attribute>) {
    fn key(text: &str) -> (u8, &str) {
        if text.starts_with('"') {
            (u8::MAX, string_attribute_key(text))
        } else {
            let name = attribute_name(text);
            attribute_kind(name).map_or((u8::MAX - 1, name), |kind| (kind, ""))
        }
    }
    fn order(a: &str, b: &str) -> Ordering {
        let (a, b) = (key(a), key(b));
        a.0.cmp(&b.0).then_with(|| compare_keys(a.1, b.1))
    }
    let sorted = attrs
        .windows(2)
        .all(|pair| order(&pair[0].0, &pair[1].0).is_lt());
    if sorted || attrs.iter().any(|attr| attr.0.starts_with('#')) {
        return;
    }
    // Stable, so the last of the equal ones is the one written last.
    attrs.sort_by(|a, b| order(&a.0, &b.0));
    attrs.reverse();
    attrs.dedup_by(|a, b| key(&a.0) == key(&b.0));
    attrs.reverse();
}

/// The key of a string attribute, between its quotes.
fn string_attribute_key(text: &str) -> &str {
    let rest = text.strip_prefix('"').unwrap_or(text);
    // `"` inside a key is written `\22`.
    rest.split_once('"').map_or(rest, |(key, _)| key)
}

/// The order of string attributes in a set: by the bytes of their keys.
pub(crate) fn compare_string_attributes(a: &str, b: &str) -> Ordering {
    compare_keys(string_attribute_key(a), string_attribute_key(b))
}

fn compare_keys(a: &str, b: &str) -> Ordering {
    if a.contains('\\') || b.contains('\\') {
        unescaped(a).cmp(unescaped(b))
    } else {
        a.cmp(b)
    }
}

/// The bytes that text with `\\` and `\xx` escapes stands for.
fn unescaped(text: &str) -> impl Iterator<Item = u8> {
    let mut rest = text.as_bytes();
    core::iter::from_fn(move || {
        let digit = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
        if let [b'\\', b'\\', tail @ ..] = rest {
            rest = tail;
            return Some(b'\\');
        }
        if let [b'\\', high, low, tail @ ..] = rest
            && let (Some(high), Some(low)) = (digit(*high), digit(*low))
        {
            rest = tail;
            return Some(high << 4 | low);
        }
        let (&first, tail) = rest.split_first()?;
        rest = tail;
        Some(first)
    })
}

/// The bits of `CaptureComponents`. `address` includes `address_is_null`, and
/// `provenance` includes `read_provenance`.
const CAPTURE_COMPONENTS: [(u8, &str); 4] = [
    (0b0011, "address"),
    (0b0001, "address_is_null"),
    (0b1100, "provenance"),
    (0b0100, "read_provenance"),
];

/// `CaptureInfo`: what `captures(...)` captures, other than through the
/// return value and through it. `None` for any other text.
pub fn parse_captures(text: &str) -> Option<(u8, u8)> {
    let inner = text.strip_prefix("captures(")?.strip_suffix(')')?;
    let mut other = 0;
    let mut ret = None;
    for part in inner.split(',') {
        let part = part.trim();
        let (part, through_ret) = match part.strip_prefix("ret:") {
            Some(rest) => (rest.trim(), true),
            None => (part, false),
        };
        let bits = if part == "none" {
            0
        } else {
            CAPTURE_COMPONENTS.iter().find(|(_, name)| *name == part)?.0
        };
        if through_ret && ret.is_none() {
            // What was written before is about everything else.
            ret = Some(0);
        }
        *ret.as_mut().unwrap_or(&mut other) |= bits;
    }
    Some((other, ret.unwrap_or(other)))
}

/// `operator<<` for a `CaptureInfo`.
pub fn captures_text(other: u8, ret: u8) -> String {
    fn push_components(text: &mut String, bits: u8) {
        let mut left = bits;
        let start = text.len();
        for (mask, name) in CAPTURE_COMPONENTS {
            if left & mask == mask {
                if text.len() > start {
                    text.push_str(", ");
                }
                text.push_str(name);
                left &= !mask;
            }
        }
        if text.len() == start {
            text.push_str("none");
        }
    }
    let mut text = String::from("captures(");
    if other != 0 || other == ret {
        push_components(&mut text, other);
    }
    if other != ret {
        if other != 0 {
            text.push_str(", ");
        }
        text.push_str("ret: ");
        push_components(&mut text, ret);
    }
    text.push(')');
    text
}

/// `NoFPClassName`: the classes of `nofpclass`, wider ones first.
const FP_CLASSES: [(u64, &str); 16] = [
    (0x3ff, "all"),
    (0x003, "nan"),
    (0x001, "snan"),
    (0x002, "qnan"),
    (0x204, "inf"),
    (0x004, "ninf"),
    (0x200, "pinf"),
    (0x060, "zero"),
    (0x020, "nzero"),
    (0x040, "pzero"),
    (0x090, "sub"),
    (0x010, "nsub"),
    (0x080, "psub"),
    (0x108, "norm"),
    (0x008, "nnorm"),
    (0x100, "pnorm"),
];

/// The `FPClassTest` mask of the class `name`.
pub fn fp_class_mask(name: &str) -> Option<u64> {
    FP_CLASSES
        .iter()
        .find(|(_, class)| *class == name)
        .map(|(mask, _)| *mask)
}

/// The classes of an `FPClassTest` mask as C++ prints them, or the number
/// when it has a bit that is no class.
pub fn fp_class_names(mask: u64) -> String {
    if mask == 0 {
        return "none".to_string();
    }
    let mut remaining = mask;
    let mut names = Vec::new();
    for (bits, name) in FP_CLASSES {
        if remaining & bits == bits {
            names.push(name);
            remaining &= !bits;
        }
    }
    if remaining != 0 {
        return mask.to_string();
    }
    names.join(" ")
}

/// Parses `name(first)` or `name(first, second)` into its integer operands.
pub fn parse_u32_pair(text: &str, name: &str) -> Option<(u32, Option<u32>)> {
    let text = text.trim();
    let inner = text
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let mut parts = inner.split(',');
    let first = parts.next()?.trim().parse().ok()?;
    let second = parts
        .next()
        .map(|value| value.trim().parse())
        .transpose()
        .ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((first, second))
}

/// Bit for `allockind("alloc")`.
pub const ALLOCKIND_ALLOC: u64 = 1;
/// Bit for `allockind("realloc")`.
pub const ALLOCKIND_REALLOC: u64 = 2;
/// Bit for `allockind("free")`.
pub const ALLOCKIND_FREE: u64 = 4;
/// Bit for `allockind("uninitialized")`.
pub const ALLOCKIND_UNINITIALIZED: u64 = 8;
/// Bit for `allockind("zeroed")`.
pub const ALLOCKIND_ZEROED: u64 = 16;
/// Bit for `allockind("aligned")`.
pub const ALLOCKIND_ALIGNED: u64 = 32;

/// Parses an `allockind("...")` spelling into LLVM's allocation-kind mask,
/// as LLParser::parseAllocKind does: every name must be known and at least
/// one given. Which combinations are valid is the verifier's question
/// (`allockind_errors`), as in C++.
pub fn parse_allockind(text: &str) -> Option<u64> {
    let inner = text
        .trim()
        .strip_prefix("allockind(")?
        .strip_suffix(')')?
        .trim();
    let inner = inner.strip_prefix('"')?.strip_suffix('"')?;
    let mut mask = 0u64;
    for name in inner.split(',') {
        mask |= allockind_bit(name)?;
    }
    (mask != 0).then_some(mask)
}

/// The mask bit of one allockind name.
pub fn allockind_bit(name: &str) -> Option<u64> {
    Some(match name {
        "alloc" => ALLOCKIND_ALLOC,
        "realloc" => ALLOCKIND_REALLOC,
        "free" => ALLOCKIND_FREE,
        "uninitialized" => ALLOCKIND_UNINITIALIZED,
        "zeroed" => ALLOCKIND_ZEROED,
        "aligned" => ALLOCKIND_ALIGNED,
        _ => return None,
    })
}

/// The Verifier's allockind checks on a mask, in its order: exactly one of
/// alloc, realloc and free; no modifier on free; free returns void or an
/// integer (`returns_void_or_int`); not both zeroed and uninitialized.
pub fn allockind_errors(mask: u64, returns_void_or_int: bool) -> Vec<&'static str> {
    let mut errors = Vec::new();
    let primary = mask & (ALLOCKIND_ALLOC | ALLOCKIND_REALLOC | ALLOCKIND_FREE);
    if !matches!(
        primary,
        ALLOCKIND_ALLOC | ALLOCKIND_REALLOC | ALLOCKIND_FREE
    ) {
        errors.push("'allockind()' requires exactly one of alloc, realloc, and free");
    }
    if primary == ALLOCKIND_FREE {
        if mask & (ALLOCKIND_UNINITIALIZED | ALLOCKIND_ZEROED | ALLOCKIND_ALIGNED) != 0 {
            errors.push(
                "'allockind(\"free\")' doesn't allow uninitialized, zeroed, or aligned modifiers.",
            );
        }
        if !returns_void_or_int {
            errors.push("'allockind(\"free\")' requires a void or integer return type");
        }
    }
    if mask & (ALLOCKIND_UNINITIALIZED | ALLOCKIND_ZEROED)
        == ALLOCKIND_UNINITIALIZED | ALLOCKIND_ZEROED
    {
        errors.push("'allockind()' can't be both zeroed and uninitialized");
    }
    errors
}

/// Formats an allocation-kind mask as LLVM's canonical `allockind("...")`.
pub fn allockind_text(mask: u64) -> String {
    let mut names = Vec::new();
    for (bit, name) in [
        (ALLOCKIND_ALLOC, "alloc"),
        (ALLOCKIND_REALLOC, "realloc"),
        (ALLOCKIND_FREE, "free"),
        (ALLOCKIND_UNINITIALIZED, "uninitialized"),
        (ALLOCKIND_ZEROED, "zeroed"),
        (ALLOCKIND_ALIGNED, "aligned"),
    ] {
        if mask & bit != 0 {
            names.push(name);
        }
    }
    format!("allockind(\"{}\")", names.join(","))
}

/// Returns true for `vscale_range(0)` and `vscale_range(0, 0)`, which LLVM
/// treats as if the attribute were absent.
pub fn is_absent_vscale_range(text: &str) -> bool {
    matches!(
        parse_u32_pair(text, "vscale_range"),
        Some((0, max)) if max.unwrap_or(0) == 0
    )
}

/// Bit position of the argument-memory effect in [`ParsedMemory::effects`].
pub const MEMORY_EFFECT_ARG: u8 = 0;
/// Bit position of the inaccessible-memory effect.
pub const MEMORY_EFFECT_INACCESSIBLE: u8 = 2;
/// Bit position of the other-memory effect.
pub const MEMORY_EFFECT_OTHER: u8 = 4;

/// Parsed syntax of one `memory(...)` clause.
///
/// The bit layout matches the two-bit-per-location mask used by the legacy
/// bitcode encoder. Keeping the syntax here lets the text parser reject typos
/// before the bitcode layer applies format-specific checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedMemory {
    pub effects: u8,
    pub errno: Option<u8>,
    pub default_modref: Option<u8>,
    pub target0: u8,
    pub target1: u8,
    pub target_explicit: bool,
}

/// Parses `none`, `read`, `write`, or `readwrite`.
pub fn parse_modref(text: &str) -> Option<u8> {
    match text {
        "none" => Some(0),
        "read" => Some(1),
        "write" => Some(2),
        "readwrite" => Some(3),
        _ => None,
    }
}

fn all_memory_effects(modref: u8) -> u8 {
    let modref = modref & 3;
    let mut effects = 0;
    for location in [
        MEMORY_EFFECT_ARG,
        MEMORY_EFFECT_INACCESSIBLE,
        MEMORY_EFFECT_OTHER,
    ] {
        effects |= modref << location;
    }
    effects
}

fn set_memory_effect(effects: &mut u8, location: u8, modref: u8) {
    *effects = (*effects & !(3 << location)) | ((modref & 3) << location);
}

/// Parses the complete `memory(...)` spelling, including locations that the
/// selected bitcode format may not be able to encode.
pub fn parse_memory_attribute_parts(text: &str) -> Option<ParsedMemory> {
    let inner = text.strip_prefix("memory(")?.strip_suffix(')')?;
    let mut parsed = ParsedMemory {
        effects: 0,
        errno: None,
        default_modref: None,
        target0: 0,
        target1: 0,
        target_explicit: false,
    };
    let mut seen_location = false;
    for part in inner.split(',') {
        let part = part.trim();
        if let Some((location, modref)) = part.split_once(':') {
            let modref = parse_modref(modref.trim())?;
            match location.trim() {
                "argmem" => set_memory_effect(&mut parsed.effects, MEMORY_EFFECT_ARG, modref),
                "inaccessiblemem" => {
                    set_memory_effect(&mut parsed.effects, MEMORY_EFFECT_INACCESSIBLE, modref);
                }
                "errnomem" => parsed.errno = Some(modref),
                "target_mem0" => {
                    parsed.target0 = modref;
                    parsed.target_explicit = true;
                }
                "target_mem1" => {
                    parsed.target1 = modref;
                    parsed.target_explicit = true;
                }
                "target_mem" => {
                    parsed.target0 = modref;
                    parsed.target1 = modref;
                    parsed.target_explicit = true;
                }
                _ => return None,
            }
            seen_location = true;
        } else {
            if seen_location {
                return None;
            }
            let modref = parse_modref(part)?;
            parsed.effects = all_memory_effects(modref);
            parsed.default_modref = Some(modref);
            parsed.target0 = modref;
            parsed.target1 = modref;
        }
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn attributes_match_the_oracle() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../llvm/include/llvm/IR/Attributes.td");
        let Ok(td) = std::fs::read_to_string(&path) else {
            // A sparse checkout without the oracle; CI checks out all of it.
            eprintln!("skipped: {} is missing", path.display());
            return;
        };
        // Definitions can span lines: scan the text with whitespace collapsed.
        let td = td.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut names = Vec::new();
        for definition in td.split(" def ").skip(1) {
            let Some((record, class)) = definition.split_once(':') else {
                continue;
            };
            let class = class.trim_start();
            // `emitTargetIndependentNames`: class by class, and by record
            // name in each.
            let class_rank = [
                "EnumAttr<",
                "TypeAttr<",
                "IntAttr<",
                "ConstantRangeAttr<",
                "ConstantRangeListAttr<",
            ]
            .iter()
            .position(|prefix| class.starts_with(prefix));
            if let Some((name, rest)) = class
                .split_once('<')
                .map(|(_, rest)| rest.trim_start())
                .and_then(|rest| rest.strip_prefix('"'))
                .and_then(|rest| rest.split_once('"'))
                .filter(|_| class_rank.is_some())
            {
                // The property list: `[FnAttr, ParamAttr]`.
                let properties = rest
                    .split_once('[')
                    .and_then(|(_, rest)| rest.split_once(']'))
                    .map_or("", |(list, _)| list);
                let mut positions = 0;
                for property in properties.split(',').map(str::trim) {
                    positions |= match property {
                        "FnAttr" => FN_ATTR,
                        "ParamAttr" => PARAM_ATTR,
                        "RetAttr" => RET_ATTR,
                        _ => 0,
                    };
                }
                names.push(((class_rank, record.trim()), (name, positions)));
            }
        }
        names.sort_unstable();
        let names = names.into_iter().map(|(_, entry)| entry);
        assert_eq!(
            names.collect::<Vec<_>>(),
            ATTRIBUTES,
            "regenerate ATTRIBUTES from {}",
            path.display()
        );
    }

    use super::{
        ALLOCKIND_FREE, ATTRIBUTES, FN_ATTR, PARAM_ATTR, ParsedMemory, RET_ATTR, allockind_errors,
        allockind_text, is_absent_vscale_range, parse_allockind, parse_memory_attribute_parts,
        parse_u32_pair,
    };

    #[test]
    fn allockind_round_trips_and_rejects_invalid_combinations() {
        assert_eq!(parse_allockind("allockind(\"alloc,zeroed\")"), Some(17));
        assert_eq!(
            parse_allockind("allockind(\"aligned,alloc,zeroed\")"),
            Some(49)
        );
        assert_eq!(allockind_text(49), "allockind(\"alloc,zeroed,aligned\")");
        // Unknown and missing names do not parse; invalid combinations do,
        // and the verifier rejects them.
        assert_eq!(parse_allockind("allockind(\"fjord\")"), None);
        assert_eq!(parse_allockind("allockind(\"\")"), None);
        for (text, errors) in [
            ("allockind(\"alloc,free\")", 1),
            ("allockind(\"free,zeroed\")", 1),
            ("allockind(\"alloc,zeroed,uninitialized\")", 1),
            ("allockind(\"aligned\")", 1),
        ] {
            let mask = parse_allockind(text).expect(text);
            assert_eq!(allockind_errors(mask, true).len(), errors, "{text}");
        }
        assert_eq!(allockind_errors(ALLOCKIND_FREE, false).len(), 1);
        assert_eq!(parse_allockind("allockind(\"bogus\")"), None);
    }

    #[test]
    fn zero_vscale_range_is_absent() {
        assert!(is_absent_vscale_range("vscale_range(0)"));
        assert!(is_absent_vscale_range(" vscale_range(0, 0) "));
        assert!(!is_absent_vscale_range("vscale_range(2)"));
        assert!(!is_absent_vscale_range("vscale_range(0, 1)"));
        assert!(!is_absent_vscale_range("nounwind"));
    }

    #[test]
    fn parses_pairs() {
        assert_eq!(
            parse_u32_pair("vscale_range(2)", "vscale_range"),
            Some((2, None))
        );
        assert_eq!(
            parse_u32_pair("vscale_range(1, 16)", "vscale_range"),
            Some((1, Some(16)))
        );
        assert_eq!(parse_u32_pair("vscale_range(1,2,3)", "vscale_range"), None);
    }

    #[test]
    fn parses_memory_syntax() {
        assert_eq!(
            parse_memory_attribute_parts("memory(read)"),
            Some(ParsedMemory {
                effects: 0x15,
                errno: None,
                default_modref: Some(1),
                target0: 1,
                target1: 1,
                target_explicit: false,
            })
        );
        assert_eq!(
            parse_memory_attribute_parts("memory(argmem: read, target_mem0: write)")
                .map(|parsed| (parsed.effects, parsed.target0, parsed.target1)),
            Some((1, 2, 0))
        );
    }

    #[test]
    fn rejects_malformed_memory_syntax() {
        for text in [
            "memory(raed)",
            "memory(argmem: raed)",
            "memory(argmem read)",
            "memory(foo: read)",
            "memory(argmem: read, read)",
            "memory(read,)",
            "memory()",
            "memory(read",
        ] {
            assert_eq!(parse_memory_attribute_parts(text), None, "{text}");
        }
    }
}
