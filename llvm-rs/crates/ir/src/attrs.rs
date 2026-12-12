//! Shared textual attribute semantics used by the parser, verifier, and
//! bitcode layer.

/// The attribute keywords of `llvm/include/llvm/IR/Attributes.td` (enum, int,
/// type and constant-range attributes): the identifiers `tokenToAttribute`
/// in LLParser maps to an attribute. Sorted; `attribute_keywords_match_the_oracle`
/// checks the list against the file.
pub const ATTRIBUTE_KEYWORDS: &[&str] = &[
    "align",
    "alignstack",
    "allocalign",
    "allockind",
    "allocptr",
    "allocsize",
    "alwaysinline",
    "alwaysuniform",
    "builtin",
    "byref",
    "byval",
    "captures",
    "cold",
    "convergent",
    "coro_elide_safe",
    "coro_only_destroy_when_complete",
    "dead_on_return",
    "dead_on_unwind",
    "denormal_fpenv",
    "dereferenceable",
    "dereferenceable_or_null",
    "disable_sanitizer_instrumentation",
    "elementtype",
    "flatten",
    "fn_ret_thunk_extern",
    "hot",
    "hybrid_patchable",
    "immarg",
    "inalloca",
    "initializes",
    "inlinehint",
    "inreg",
    "jumptable",
    "likely_module_local",
    "memory",
    "minsize",
    "mustprogress",
    "naked",
    "nest",
    "noalias",
    "nobuiltin",
    "nocallback",
    "nocf_check",
    "nocreateundeforpoison",
    "nodivergencesource",
    "noduplicate",
    "noext",
    "nofpclass",
    "nofree",
    "nofreeobj",
    "noimplicitfloat",
    "noinline",
    "noipa",
    "nomerge",
    "nonlazybind",
    "nonnull",
    "nooutline",
    "noprofile",
    "norecurse",
    "noredzone",
    "noreturn",
    "nosanitize_bounds",
    "nosanitize_coverage",
    "nosync",
    "noundef",
    "nounwind",
    "null_pointer_is_valid",
    "optdebug",
    "optforfuzzing",
    "optnone",
    "optsize",
    "preallocated",
    "presplitcoroutine",
    "range",
    "readnone",
    "readonly",
    "returned",
    "returns_twice",
    "safestack",
    "sanitize_address",
    "sanitize_alloc_token",
    "sanitize_concurrency",
    "sanitize_hwaddress",
    "sanitize_memory",
    "sanitize_memtag",
    "sanitize_numerical_stability",
    "sanitize_realtime",
    "sanitize_realtime_blocking",
    "sanitize_thread",
    "sanitize_type",
    "shadowcallstack",
    "signext",
    "skipprofile",
    "speculatable",
    "speculative_load_hardening",
    "sret",
    "ssp",
    "sspreq",
    "sspstrong",
    "strictfp",
    "swiftasync",
    "swifterror",
    "swiftself",
    "uwtable",
    "vscale_range",
    "willreturn",
    "writable",
    "writeonly",
    "zeroext",
];

/// Keywords that LLParser's `upgradeMemoryAttr` turns into `memory(...)`.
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
    ATTRIBUTE_KEYWORDS.binary_search(&name).is_ok() || LEGACY_MEMORY_KEYWORDS.contains(&name)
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

/// Parses an `allockind("...")` spelling into LLVM's allocation-kind mask.
///
/// Returns `None` for unknown names or for invalid combinations:
/// exactly one of alloc, realloc, and free is required; free cannot carry a
/// modifier; and zeroed and uninitialized are mutually exclusive.
pub fn parse_allockind(text: &str) -> Option<u64> {
    let inner = text
        .trim()
        .strip_prefix("allockind(")?
        .strip_suffix(')')?
        .trim();
    let inner = inner.strip_prefix('"')?.strip_suffix('"')?;
    let mut mask = 0u64;
    for name in inner.split(',') {
        let bit = match name.trim() {
            "alloc" => ALLOCKIND_ALLOC,
            "realloc" => ALLOCKIND_REALLOC,
            "free" => ALLOCKIND_FREE,
            "uninitialized" => ALLOCKIND_UNINITIALIZED,
            "zeroed" => ALLOCKIND_ZEROED,
            "aligned" => ALLOCKIND_ALIGNED,
            _ => return None,
        };
        mask |= bit;
    }
    let primary = mask & (ALLOCKIND_ALLOC | ALLOCKIND_REALLOC | ALLOCKIND_FREE);
    if !matches!(
        primary,
        ALLOCKIND_ALLOC | ALLOCKIND_REALLOC | ALLOCKIND_FREE
    ) {
        return None;
    }
    if mask & ALLOCKIND_FREE != 0
        && mask & (ALLOCKIND_UNINITIALIZED | ALLOCKIND_ZEROED | ALLOCKIND_ALIGNED) != 0
    {
        return None;
    }
    if mask & ALLOCKIND_UNINITIALIZED != 0 && mask & ALLOCKIND_ZEROED != 0 {
        return None;
    }
    Some(mask)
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
    fn attribute_keywords_match_the_oracle() {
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
            let Some((_, class)) = definition.split_once(':') else {
                continue;
            };
            let class = class.trim_start();
            let is_keyword = [
                "EnumAttr<",
                "IntAttr<",
                "TypeAttr<",
                "ConstantRangeAttr<",
                "ConstantRangeListAttr<",
            ]
            .iter()
            .any(|prefix| class.starts_with(prefix));
            if let Some(name) = class
                .split_once('<')
                .map(|(_, rest)| rest.trim_start())
                .and_then(|rest| rest.strip_prefix('"'))
                .and_then(|rest| rest.split_once('"'))
                .map(|(name, _)| name)
                .filter(|_| is_keyword)
            {
                names.push(name);
            }
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names,
            ATTRIBUTE_KEYWORDS,
            "regenerate ATTRIBUTE_KEYWORDS from {}",
            path.display()
        );
    }

    use super::{
        ATTRIBUTE_KEYWORDS, ParsedMemory, allockind_text, is_absent_vscale_range, parse_allockind,
        parse_memory_attribute_parts, parse_u32_pair,
    };

    #[test]
    fn allockind_round_trips_and_rejects_invalid_combinations() {
        assert_eq!(parse_allockind("allockind(\"alloc,zeroed\")"), Some(17));
        assert_eq!(
            parse_allockind("allockind(\"aligned,alloc,zeroed\")"),
            Some(49)
        );
        assert_eq!(allockind_text(49), "allockind(\"alloc,zeroed,aligned\")");
        assert_eq!(parse_allockind("allockind(\"alloc,free\")"), None);
        assert_eq!(parse_allockind("allockind(\"free,zeroed\")"), None);
        assert_eq!(
            parse_allockind("allockind(\"alloc,zeroed,uninitialized\")"),
            None
        );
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
