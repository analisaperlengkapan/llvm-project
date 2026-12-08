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

fn format_layout(bits: u128, layout: &Layout) -> Option<String> {
    if bits & layout.exp_all != layout.exp_all {
        return None;
    }
    if layout.integer != 0 && bits & layout.integer == 0 {
        return None;
    }
    let sign = if bits & layout.sign != 0 { "-" } else { "+" };
    let fraction = bits & layout.frac_mask;
    if fraction == 0 {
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
    let text = format_layout(bits, &layout(kind)?)?;
    (parse_special(&text, kind) == Some(bits)).then_some(text)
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

/// Formats a finite fp128 value in LLVM's decimal form, using the exponent
/// range of the full 128-bit type rather than narrowing to `f64`.
pub(crate) fn fp128_decimal_text(bits: u128) -> Option<String> {
    let exp = ((bits >> 112) & 0x7fff) as i32;
    if exp == 0x7fff {
        return None;
    }
    let fraction = bits & ((1u128 << 112) - 1);
    let sign = if bits >> 127 != 0 { "-" } else { "" };
    if exp == 0 && fraction == 0 {
        return Some(format!("{sign}0.000000e+00"));
    }
    let mantissa = if exp == 0 {
        fraction
    } else {
        fraction | (1u128 << 112)
    };
    let exponent = if exp == 0 { -16382 } else { exp - 16383 };
    let shift = 60;
    let top = (mantissa >> shift) as f64;
    let rest = (mantissa & ((1u128 << shift) - 1)) as f64 / (1u128 << shift) as f64;
    let value = (top + rest) / (1u128 << 52) as f64;
    let log10 = f64::from(exponent) * std::f64::consts::LOG10_2 + value.log10();
    let mut decimal_exponent = log10.floor() as i32;
    let mut digits = 10f64
        .powf(log10 - f64::from(decimal_exponent) + 5.0)
        .round();
    if digits >= 1_000_000.0 {
        digits /= 10.0;
        decimal_exponent += 1;
    }
    let digits = digits as u64;
    let text = format!("{digits:06}");
    Some(format!(
        "{sign}{}.{}0e{decimal_exponent:+03}",
        &text[..1],
        &text[1..]
    ))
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
