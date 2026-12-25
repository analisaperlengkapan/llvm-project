//! Floating-point bit layouts for special literals.

use crate::ty::FloatKind;

#[derive(Clone, Copy)]
enum SpecialClass {
    Inf,
    QuietNan,
    SignalingNan,
}

struct Layout {
    sign: u128,
    exp_all: u128,
    frac_mask: u128,
    quiet: u128,
    integer: u128,
    frac_bits: u32,
}

fn layout(kind: FloatKind) -> Option<Layout> {
    let (total, exp_bits, frac_bits, integer) = match kind {
        FloatKind::Half => (16, 5, 10, false),
        FloatKind::BFloat => (16, 8, 7, false),
        FloatKind::Float => (32, 8, 23, false),
        FloatKind::Double => (64, 11, 52, false),
        FloatKind::Fp128 => (128, 15, 112, false),
        FloatKind::X86Fp80 => (80, 15, 63, true),
        FloatKind::PpcFp128 => return None,
    };
    Some(Layout {
        sign: 1u128 << (total - 1),
        exp_all: ((1u128 << exp_bits) - 1) << (total - 1 - exp_bits),
        frac_mask: (1u128 << frac_bits) - 1,
        quiet: 1u128 << (frac_bits - 1),
        integer: if integer { 1u128 << frac_bits } else { 0 },
        frac_bits,
    })
}

fn special_bits(layout: &Layout, negative: bool, class: SpecialClass, payload: u128) -> u128 {
    let fraction = match class {
        SpecialClass::Inf => 0,
        SpecialClass::QuietNan => layout.quiet | (payload & layout.frac_mask & !layout.quiet),
        SpecialClass::SignalingNan => {
            let payload = payload & layout.frac_mask & !layout.quiet;
            if payload == 0 {
                1u128 << (layout.frac_bits - 2)
            } else {
                payload
            }
        }
    };
    let sign = if negative { layout.sign } else { 0 };
    sign | layout.exp_all | layout.integer | fraction
}

fn parse_payload(text: &str) -> Option<u128> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u128::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Parses a signed LLVM special float literal such as `+inf`, `-qnan`, or
/// `+snan(0x1)` into its target bit pattern.
pub(crate) fn parse_special(text: &str, kind: FloatKind) -> Option<u128> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+')?),
    };
    let (class, payload) = if unsigned == "inf" {
        (SpecialClass::Inf, 0)
    } else if unsigned == "qnan" {
        (SpecialClass::QuietNan, 0)
    } else if let Some(payload) = unsigned
        .strip_prefix("nan(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        (SpecialClass::QuietNan, parse_payload(payload)?)
    } else {
        let payload = unsigned
            .strip_prefix("snan(")
            .and_then(|rest| rest.strip_suffix(')'))?;
        (SpecialClass::SignalingNan, parse_payload(payload)?)
    };
    if kind == FloatKind::PpcFp128 {
        // LLVM's PPCDoubleDouble APFloat canonicalizes every NaN to quiet with
        // an empty payload.
        let class = if matches!(class, SpecialClass::Inf) {
            class
        } else {
            SpecialClass::QuietNan
        };
        let payload = if matches!(class, SpecialClass::QuietNan) {
            0
        } else {
            payload
        };
        let high = special_bits(&layout(FloatKind::Double)?, negative, class, payload);
        return Some(high << 64);
    }
    let layout = layout(kind)?;
    Some(special_bits(&layout, negative, class, payload))
}

fn format_payload(payload: u128) -> String {
    format!("0x{payload:X}")
}

/// The bits `APFloat` gives back for an x86_fp80 value it was given
/// (`initFromIEEEAPInt`, `convertIEEEFloatToAPInt`). A pseudo-denormal
/// (exponent field zero, integer bit set) is the value with exponent field
/// one, and an unnormal (another exponent, integer bit clear) is a NaN. C++
/// has no other way to hold the value, so constants keep these bits.
pub fn canonical_x86_fp80(bits: u128) -> u128 {
    const INTEGER: u128 = 1 << 63;
    const EXPONENT: u128 = 0x7fff << 64;
    let bits = bits & ((1 << 80) - 1);
    match (bits & EXPONENT == 0, bits & INTEGER == 0) {
        (true, false) => bits | 1 << 64,
        (false, true) => bits | EXPONENT,
        _ => bits,
    }
}

fn format_layout(bits: u128, layout: &Layout) -> Option<String> {
    if bits & layout.exp_all != layout.exp_all {
        return None;
    }
    let sign = if bits & layout.sign != 0 { "-" } else { "+" };
    let fraction = bits & layout.frac_mask;
    // Without its integer bit an x87 infinity is a signaling NaN.
    if fraction == 0 && bits & layout.integer == layout.integer {
        return Some(format!("{sign}inf"));
    }
    let quiet = bits & layout.quiet != 0;
    let payload = fraction & !layout.quiet;
    Some(if quiet {
        if payload == 0 {
            format!("{sign}qnan")
        } else {
            format!("{sign}nan({})", format_payload(payload))
        }
    } else {
        format!("{sign}snan({})", format_payload(payload))
    })
}

/// Formats a special float bit pattern in LLVM's canonical text form.
pub(crate) fn format_special(bits: u128, kind: FloatKind) -> Option<String> {
    let value = match kind {
        FloatKind::Half => Some(half_to_f64((bits & 0xffff) as u16)),
        FloatKind::BFloat => Some(bfloat_to_f64((bits & 0xffff) as u16)),
        FloatKind::Float => Some(f64::from(f32::from_bits((bits & 0xffff_ffff) as u32))),
        FloatKind::Double => Some(f64::from_bits((bits & 0xffff_ffff_ffff_ffff) as u64)),
        FloatKind::X86Fp80 => x86_to_f64_exact(bits),
        FloatKind::Fp128 => fp128_to_f64_exact(bits),
        FloatKind::PpcFp128 => ppc_to_f64_exact(bits),
    };
    if value == Some(0.0) {
        return None;
    }
    if kind == FloatKind::PpcFp128 {
        if bits as u64 != 0 {
            return None;
        }
        let high = (bits >> 64) as u64;
        let text = format_layout(u128::from(high), &layout(FloatKind::Double)?)?;
        return (parse_special(&text, kind) == Some(bits)).then_some(text);
    }
    // Reading the text back gives the same bits, except for an x87 NaN
    // without its integer bit: C++ prints that NaN like any other.
    format_layout(bits, &layout(kind)?)
}

/// Converts IEEE half bits to a double.
pub(crate) fn half_to_f64(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((bits >> 10) & 0x1f);
    let frac = f64::from(bits & 0x3ff);
    if exp == 0 {
        if frac == 0.0 {
            sign * 0.0
        } else {
            sign * frac * 2f64.powi(-24)
        }
    } else if exp == 0x1f {
        if frac == 0.0 {
            sign * f64::INFINITY
        } else {
            f64::NAN
        }
    } else {
        sign * (1.0 + frac / 1024.0) * 2f64.powi(exp - 15)
    }
}

/// Converts bfloat16 bits to a double.
pub(crate) fn bfloat_to_f64(bits: u16) -> f64 {
    f64::from(f32::from_bits(u32::from(bits) << 16))
}

/// Formats a finite constant in LLVM's decimal form: six significant digits
/// in scientific notation, as C++ `APFloat::toString(6, 0, false)` writes
/// them, with the same exact arithmetic, so no digit depends on a
/// floating-point library. The printer still checks that the text reads
/// back as the same value, as C++ does, and writes hex otherwise. `None`
/// for infinity, NaN, an x87 unnormal (C++ reads it as a NaN) and a
/// ppc_fp128 whose second double is not zero.
pub(crate) fn decimal_text(bits: u128, kind: FloatKind) -> Option<String> {
    let (negative, mantissa, exponent) = finite_parts(bits, kind)?;
    let sign = if negative { "-" } else { "" };
    if mantissa == 0 {
        return Some(format!("{sign}0.000000e+00"));
    }
    // The text reads back as the value only if some decimal of at most six
    // digits does. For a float or a double the shortest decimal that reads
    // back tells that cheaply, so most values skip the exact digits. (A
    // ppc_fp128 here is its first double; reading it back is stricter.)
    let shortest = match kind {
        FloatKind::Float => Some(format!("{:e}", f32::from_bits(bits as u32))),
        FloatKind::Double => Some(format!("{:e}", f64::from_bits(bits as u64))),
        FloatKind::PpcFp128 => Some(format!("{:e}", f64::from_bits((bits >> 64) as u64))),
        _ => None,
    };
    if let Some(shortest) = shortest {
        let mantissa = shortest.split('e').next().unwrap_or(&shortest);
        if mantissa.bytes().filter(u8::is_ascii_digit).count() > 6 {
            return None;
        }
    }
    let (digits, decimal_exponent) = decimal_digits(mantissa, exponent, 6)?;
    let (first, rest) = digits.split_at(1);
    let zeros = "0".repeat(6usize.saturating_sub(rest.len()));
    let exponent = decimal_exponent + rest.len() as i64;
    Some(format!("{sign}{first}.{rest}{zeros}e{exponent:+03}"))
}

/// A finite value as `(negative, mantissa, exponent)`, worth
/// `mantissa * 2^exponent`, read as C++ `APFloat` reads the bits: an x87
/// denormal keeps its explicit integer bit, at the minimum exponent.
fn finite_parts(bits: u128, kind: FloatKind) -> Option<(bool, u128, i32)> {
    let (bits, kind) = match kind {
        // The second double must be zero; the first one is the value.
        FloatKind::PpcFp128 if bits as u64 == 0 => (bits >> 64, FloatKind::Double),
        FloatKind::PpcFp128 => return None,
        _ => (bits, kind),
    };
    let (exp_bits, frac_bits, explicit_integer) = match kind {
        FloatKind::Half => (5u32, 10u32, false),
        FloatKind::BFloat => (8, 7, false),
        FloatKind::Float => (8, 23, false),
        FloatKind::Double => (11, 52, false),
        FloatKind::Fp128 => (15, 112, false),
        FloatKind::X86Fp80 => (15, 63, true),
        FloatKind::PpcFp128 => return None,
    };
    let exp_shift = frac_bits + u32::from(explicit_integer);
    let negative = (bits >> (exp_shift + exp_bits)) & 1 != 0;
    let exp_field = ((bits >> exp_shift) & ((1u128 << exp_bits) - 1)) as i32;
    if exp_field == (1 << exp_bits) - 1 {
        return None;
    }
    let fraction = bits & ((1u128 << frac_bits) - 1);
    let integer = if explicit_integer {
        let integer = (bits >> frac_bits) & 1;
        if exp_field != 0 && integer == 0 {
            return None;
        }
        integer
    } else {
        u128::from(exp_field != 0)
    };
    let bias = (1 << (exp_bits - 1)) - 1;
    let exponent = exp_field.max(1) - bias - frac_bits as i32;
    Some((negative, fraction | (integer << frac_bits), exponent))
}

/// The decimal digits of `mantissa * 2^exponent` (`mantissa` not zero),
/// rounded to `precision` significant digits the way C++ `toStringImpl`
/// rounds them, with the power of ten of the last digit. Trailing zeros are
/// dropped. C++ first truncates the digits its estimate says are not needed,
/// then rounds half up on the next digit alone; this follows it step by
/// step, so the result matches it even where a correctly rounded conversion
/// would not.
fn decimal_digits(mantissa: u128, exponent: i32, precision: usize) -> Option<(String, i64)> {
    use crate::parser::BigUint;

    // 5^13 is the largest power of five in a u32.
    const FIVE_POW_13: u32 = 1_220_703_125;
    fn mul_pow5(value: &mut BigUint, count: usize) {
        for _ in 0..count / 13 {
            value.mul_small(FIVE_POW_13);
        }
        value.mul_small(5u32.pow((count % 13) as u32));
    }
    fn div_pow5(value: &mut BigUint, count: usize) {
        for _ in 0..count / 13 {
            value.div_small(FIVE_POW_13);
        }
        value.div_small(5u32.pow((count % 13) as u32));
    }

    if mantissa == 0 {
        return None;
    }
    // Ignore trailing binary zeros.
    let zeros = mantissa.trailing_zeros();
    let mantissa = mantissa >> zeros;
    let exponent = i64::from(exponent) + i64::from(zeros);
    // The value is `integer * 10^decimal_exponent`: 2^-n is 5^n * 10^-n.
    let mut integer = BigUint::from_u128(mantissa);
    let negative = usize::try_from(-exponent).unwrap_or(0);
    let positive = usize::try_from(exponent).unwrap_or(0);
    mul_pow5(&mut integer, negative);
    let bit_len = integer.bit_len() + positive;
    // Drop the digits C++ estimates are beyond `precision` (196/59 is a
    // slight overestimate of log2(10)), truncating. 10^t is 2^t * 5^t.
    let required = (precision * 196).div_ceil(59);
    let tens = if bit_len > required {
        (bit_len - required) * 59 / 196
    } else {
        0
    };
    let integer = if tens == 0 {
        let mut integer = integer;
        integer.shl_assign(positive);
        integer
    } else if negative >= tens {
        // m * 5^n / 10^t is m * 5^(n - t) / 2^t: build that smaller product
        // rather than divide the large one by 5^t.
        let mut integer = BigUint::from_u128(mantissa);
        mul_pow5(&mut integer, negative - tens);
        integer.shr_assign(tens);
        integer
    } else {
        // m * 2^p * 5^n / 10^t is m * 2^(p - t) / 5^(t - n). Rounding down
        // at each step rounds the whole quotient down.
        let mut integer = BigUint::from_u128(mantissa);
        if positive >= tens {
            integer.shl_assign(positive - tens);
        } else {
            integer.shr_assign(tens - positive);
        }
        div_pow5(&mut integer, tens - negative);
        integer
    };
    let mut decimal_exponent = i64::try_from(tens).ok()? - i64::try_from(negative).ok()?;
    if !(1..=64).contains(&integer.bit_len()) {
        return None;
    }
    let mut digits = (integer.to_u128() as u64).to_string();
    // Drop trailing zeros, then round half up on the first digit beyond
    // `precision`, dropping the zeros a carry leaves.
    let trimmed = digits.trim_end_matches('0').len();
    decimal_exponent += (digits.len() - trimmed) as i64;
    digits.truncate(trimmed);
    if digits.len() > precision {
        let dropped = digits.len() - precision;
        let round_up = digits.as_bytes()[precision] >= b'5';
        digits.truncate(precision);
        decimal_exponent += dropped as i64;
        if round_up {
            let kept: u64 = digits.parse().ok()?;
            digits = (kept + 1).to_string();
            if digits.len() > precision {
                // 999999 + 1: one digit is left.
                digits.truncate(1);
                decimal_exponent += precision as i64;
            }
        }
        let trimmed = digits.trim_end_matches('0').len();
        decimal_exponent += (digits.len() - trimmed) as i64;
        digits.truncate(trimmed);
    }
    Some((digits, decimal_exponent))
}

/// Returns the exact double value of an fp128 constant, when it is representable.
pub(crate) fn fp128_to_f64_exact(bits: u128) -> Option<f64> {
    let sign = ((bits >> 127) as u64) << 63;
    let exp = ((bits >> 112) & 0x7fff) as i32;
    let frac = bits & ((1u128 << 112) - 1);
    if exp == 0x7fff {
        return None;
    }
    if exp == 0 {
        return (frac == 0).then_some(f64::from_bits(sign));
    }
    let unbiased = exp - 16383;
    if !(-1022..=1023).contains(&unbiased) || frac & ((1u128 << 60) - 1) != 0 {
        return None;
    }
    let f64_exp = (unbiased + 1023) as u64;
    Some(f64::from_bits(
        sign | (f64_exp << 52) | ((frac >> 60) as u64),
    ))
}

/// Returns the exact double value of an x86_fp80 constant, when representable.
pub(crate) fn x86_to_f64_exact(bits: u128) -> Option<f64> {
    let sign = (((bits >> 79) & 1) as u64) << 63;
    let exp = ((bits >> 64) & 0x7fff) as i32;
    let integer = (bits >> 63) & 1;
    let frac = bits & ((1u128 << 63) - 1);
    if exp == 0 {
        return (integer == 0 && frac == 0).then_some(f64::from_bits(sign));
    }
    if exp == 0x7fff || integer == 0 {
        return None;
    }
    let unbiased = exp - 16383;
    if !(-1022..=1023).contains(&unbiased) || frac & ((1u128 << 11) - 1) != 0 {
        return None;
    }
    let f64_exp = (unbiased + 1023) as u64;
    Some(f64::from_bits(
        sign | (f64_exp << 52) | ((frac >> 11) as u64),
    ))
}

/// Returns the exact double value of a ppc_fp128 constant, when the low word is zero.
pub(crate) fn ppc_to_f64_exact(bits: u128) -> Option<f64> {
    (bits as u64 == 0).then(|| f64::from_bits((bits >> 64) as u64))
}
