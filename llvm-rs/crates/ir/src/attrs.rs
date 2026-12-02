//! Shared textual attribute semantics used by the parser, verifier, and
//! bitcode layer.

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

/// Returns true for `vscale_range(0)` and `vscale_range(0, 0)`, which LLVM
/// treats as if the attribute were absent.
pub fn is_absent_vscale_range(text: &str) -> bool {
    matches!(
        parse_u32_pair(text, "vscale_range"),
        Some((0, max)) if max.unwrap_or(0) == 0
    )
}

#[cfg(test)]
mod tests {
    use super::{is_absent_vscale_range, parse_u32_pair};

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
}
