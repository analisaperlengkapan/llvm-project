//! Inline assembly constraint strings, as `llvm/lib/IR/InlineAsm.cpp` reads
//! them: enough to check them (`InlineAsm::verify`) and the calls that use
//! them (`Verifier::verifyInlineAsmCall`). Codes are not kept.

use crate::ty::{Type, TypeId, TypeTable};

/// `InlineAsm::ConstraintPrefix`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstraintKind {
    Input,
    Output,
    Clobber,
    Label,
}

/// One comma-separated constraint (`InlineAsm::ConstraintInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constraint {
    pub kind: ConstraintKind,
    /// `*`: the operand is a pointer to the value.
    pub is_indirect: bool,
    /// The constraint whose matching input this output has, if any.
    matching_input: Option<usize>,
    /// Per alternative (`a|b`), the same.
    alternatives: Vec<Option<usize>>,
}

impl Constraint {
    /// `ConstraintInfo::hasArg`: whether the constraint takes a call
    /// argument.
    pub fn has_arg(&self) -> bool {
        self.kind == ConstraintKind::Input
            || (self.kind == ConstraintKind::Output && self.is_indirect)
    }
}

/// `InlineAsm::ParseConstraints`: every constraint, or none when one of them
/// is malformed, as in C++.
pub fn parse_constraints(text: &[u8]) -> Vec<Constraint> {
    let mut result: Vec<Constraint> = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let end = text[start..]
            .iter()
            .position(|byte| *byte == b',')
            .map_or(text.len(), |offset| start + offset);
        // An empty constraint, as in ",,".
        if end == start {
            return Vec::new();
        }
        let Some(constraint) = parse_one(&text[start..end], &mut result) else {
            return Vec::new();
        };
        result.push(constraint);
        start = end;
        if start < text.len() {
            start += 1;
            // "xyz," is malformed.
            if start == text.len() {
                return Vec::new();
            }
        }
    }
    result
}

/// `ConstraintInfo::Parse` for a non-empty `text`, or `None` if LLVM does not
/// understand it. A matching input marks the output it matches in
/// `so_far`.
///
/// Where C++ reads past the constraint (`^` with fewer than two letters left,
/// `@N` with fewer than N) or fails an assertion (`@` without a digit from 1
/// to 9), this rejects the constraint (divergence D-0008).
fn parse_one(text: &[u8], so_far: &mut [Constraint]) -> Option<Constraint> {
    let alternative_count = text.iter().filter(|byte| **byte == b'|').count() + 1;
    let multiple = alternative_count > 1;
    let mut constraint = Constraint {
        kind: ConstraintKind::Input,
        is_indirect: false,
        matching_input: None,
        alternatives: if multiple {
            vec![None; alternative_count]
        } else {
            Vec::new()
        },
    };
    let mut alternative = 0;
    let mut early_clobber = false;
    let mut commutative = false;
    let at = |index: usize| text.get(index).copied();
    let mut i = 0;

    // Prefixes.
    match text[0] {
        b'~' => {
            constraint.kind = ConstraintKind::Clobber;
            i += 1;
            // '{' must immediately follow '~'.
            if i < text.len() && text[i] != b'{' {
                return None;
            }
        }
        b'=' => {
            constraint.kind = ConstraintKind::Output;
            i += 1;
        }
        b'!' => {
            constraint.kind = ConstraintKind::Label;
            i += 1;
        }
        _ => {}
    }
    if at(i) == Some(b'*') {
        constraint.is_indirect = true;
        i += 1;
    }
    // Just a prefix, like "==" or "~".
    if i == text.len() {
        return None;
    }

    // Modifiers.
    loop {
        match text[i] {
            b'&' => {
                // Only an output can be early clobber, once.
                if constraint.kind != ConstraintKind::Output || early_clobber {
                    return None;
                }
                early_clobber = true;
            }
            b'%' => {
                // A clobber cannot commute; '%' only once.
                if constraint.kind == ConstraintKind::Clobber || commutative {
                    return None;
                }
                commutative = true;
            }
            // Comments and register preferences are not supported.
            b'#' | b'*' => return None,
            _ => break,
        }
        i += 1;
        // Just prefixes and modifiers.
        if i == text.len() {
            return None;
        }
    }

    // Constraint codes.
    while i < text.len() {
        match text[i] {
            b'{' => {
                // A physical register: "{foo" is malformed.
                let close = text[i + 1..].iter().position(|byte| *byte == b'}')?;
                i += close + 2;
            }
            b'0'..=b'9' => {
                let digits = i;
                while i < text.len() && text[i].is_ascii_digit() {
                    i += 1;
                }
                let index = atoi(&text[digits..i]) as usize;
                // A matching input names an earlier output.
                if index >= so_far.len()
                    || so_far[index].kind != ConstraintKind::Output
                    || constraint.kind != ConstraintKind::Input
                {
                    return None;
                }
                // An output matches one input at most.
                let current = so_far.len();
                if multiple {
                    let slot = so_far[index].alternatives.get_mut(alternative)?;
                    if slot.is_some() {
                        return None;
                    }
                    *slot = Some(current);
                } else {
                    if so_far[index]
                        .matching_input
                        .is_some_and(|input| input != current)
                    {
                        return None;
                    }
                    so_far[index].matching_input = Some(current);
                }
            }
            b'|' => {
                alternative += 1;
                i += 1;
            }
            // A two-letter code.
            b'^' => {
                if i + 3 > text.len() {
                    return None;
                }
                i += 3;
            }
            // `@N` and an N-letter code.
            b'@' => {
                let count = match at(i + 1) {
                    Some(digit @ b'1'..=b'9') => usize::from(digit - b'0'),
                    _ => return None,
                };
                if i + 2 + count > text.len() {
                    return None;
                }
                i += 2 + count;
            }
            // A one-letter code.
            _ => i += 1,
        }
    }
    Some(constraint)
}

/// `atoi`, which is `(int)strtol(text, NULL, 10)`: saturate at the `long`
/// limit, then keep the low 32 bits. C++ then reads the result as unsigned.
fn atoi(digits: &[u8]) -> u32 {
    let mut value: i64 = 0;
    for digit in digits {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(digit - b'0'));
    }
    value as i32 as u32
}

/// `InlineAsm::verify`: whether `constraints` fit the function type
/// `fn_ty`. The message is C++'s. Labels are checked by the verifier.
pub fn verify(types: &TypeTable, fn_ty: TypeId, constraints: &[u8]) -> Result<(), &'static str> {
    if !types.is_valid(fn_ty) {
        return Ok(());
    }
    let Type::Function {
        ret,
        params,
        varargs,
    } = types.get(fn_ty)
    else {
        return Ok(());
    };
    if *varargs {
        return Err("inline asm cannot be variadic");
    }
    let parsed = parse_constraints(constraints);
    if parsed.is_empty() && !constraints.is_empty() {
        return Err("failed to parse constraints");
    }
    let (mut outputs, mut inputs, mut clobbers, mut indirect, mut labels) = (0, 0, 0, 0, 0);
    for constraint in &parsed {
        match constraint.kind {
            ConstraintKind::Output => {
                if inputs - indirect != 0 || clobbers != 0 || labels != 0 {
                    return Err(
                        "output constraint occurs after input, clobber or label constraint",
                    );
                }
                if constraint.is_indirect {
                    // An indirect output is an input too.
                    indirect += 1;
                    if clobbers != 0 {
                        return Err("input constraint occurs after clobber constraint");
                    }
                    inputs += 1;
                } else {
                    outputs += 1;
                }
            }
            ConstraintKind::Input => {
                if clobbers != 0 {
                    return Err("input constraint occurs after clobber constraint");
                }
                inputs += 1;
            }
            ConstraintKind::Clobber => clobbers += 1,
            ConstraintKind::Label => {
                if clobbers != 0 {
                    return Err("label constraint occurs after clobber constraint");
                }
                labels += 1;
            }
        }
    }
    let ret_struct = match types.get(*ret) {
        Type::Struct { fields, .. } => Some(fields.len()),
        _ => None,
    };
    match outputs {
        0 => {
            if !matches!(types.get(*ret), Type::Void) {
                return Err("inline asm without outputs must return void");
            }
        }
        1 => {
            if ret_struct.is_some() {
                return Err("inline asm with one output cannot return struct");
            }
        }
        _ => {
            if ret_struct != Some(outputs) {
                return Err(
                    "number of output constraints does not match number of return struct elements",
                );
            }
        }
    }
    if params.len() != inputs {
        return Err("number of input constraints does not match number of parameters");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(ConstraintKind, bool)> {
        parse_constraints(text.as_bytes())
            .iter()
            .map(|constraint| (constraint.kind, constraint.is_indirect))
            .collect()
    }

    #[test]
    fn reads_prefixes_and_indirection() {
        use ConstraintKind::*;
        assert_eq!(
            kinds("=r,=*m,r,*m,!i,~{memory}"),
            [
                (Output, false),
                (Output, true),
                (Input, false),
                (Input, true),
                (Label, false),
                (Clobber, false)
            ]
        );
        assert_eq!(
            kinds("=&r,%r,0,{ax}|{bx}"),
            [
                (Output, false),
                (Input, false),
                (Input, false),
                (Input, false)
            ]
        );
    }

    #[test]
    fn rejects_what_llvm_rejects() {
        for text in [
            ",",
            "r,",
            ",r",
            "r,,r",
            "=",
            "~",
            "~x",
            "=*",
            "&r",
            "=&&r",
            "~%{x}",
            "%%r",
            "#r",
            "=r,*%#r",
            "{r",
            "1",
            "r,0",
            "=r,0,0",
            "=r,=r,0|1",
        ] {
            assert_eq!(kinds(text), [], "{text}");
        }
    }

    #[test]
    fn reads_codes_whose_length_is_given() {
        assert_eq!(kinds("^Rg").len(), 1);
        assert_eq!(kinds("@3abc").len(), 1);
        assert_eq!(kinds("r,=r,^Rg,@2ab").len(), 4);
    }

    #[test]
    fn rejects_codes_that_run_past_the_constraint() {
        // divergence D-0008: C++ reads past the constraint or fails an
        // assertion on these.
        for text in ["^R", "^", "^R,r", "@3ab", "@", "@0", "@x", "@3ab,r"] {
            assert_eq!(kinds(text), [], "{text}");
        }
    }

    #[test]
    fn a_matching_number_is_read_like_atoi() {
        // 4294967296 fits in a `long`, and its low 32 bits are 0.
        assert_eq!(kinds("=r,4294967296").len(), 2);
        assert_eq!(atoi(b"99999999999999999999999"), u32::MAX);
    }
}
