//! Round a binary64 value directly to binary16 or bfloat16, ties to even.
use crate::ir::Scalar;

fn layout(scalar: Scalar) -> (i32, i32, i32) {
    match scalar {
        Scalar::Float(16) => (10, -14, 15),
        Scalar::BFloat16 => (7, -126, 127),
        _ => unreachable!("checked narrow floating type"),
    }
}

fn exponent(magnitude: f64) -> i32 {
    ((magnitude.to_bits() >> 52) & 2047) as i32 - 1023
}

pub(crate) fn round(value: f64, scalar: Scalar) -> f32 {
    if !value.is_finite() || value == 0.0 {
        return value as f32;
    }
    let (fraction_bits, min_exponent, max_exponent) = layout(scalar);
    let magnitude = value.abs();
    let exponent = exponent(magnitude);
    if exponent > max_exponent {
        return f32::INFINITY.copysign(value as f32);
    }
    // The step is an exact binary power. Scaling introduces no rounding
    // before round_ties_even, including at the subnormal boundary.
    let step = 2f64.powi(exponent.max(min_exponent) - fraction_bits);
    let rounded = (magnitude / step).round_ties_even() * step;
    let overflow = 2f64.powi(max_exponent + 1);
    let result = if rounded >= overflow {
        f32::INFINITY
    } else {
        rounded as f32
    };
    result.copysign(value as f32)
}

/// The sole double-rounding ambiguity is a binary64 value exactly at an
/// adjacent half-format midpoint. Those midpoints are dyadic and have at
/// most 134 decimal fractional digits. Compare the input decimal directly
/// to the exact midpoint before choosing its neighboring half value.
pub(crate) fn parse_literal(text: &str, scalar: Scalar) -> Option<u16> {
    let value = text.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let (fraction_bits, min_exponent, max_exponent) = layout(scalar);
    let magnitude = value.abs();
    let exp = exponent(magnitude);
    let mut rounded = round(value, scalar);
    if exp <= max_exponent {
        let step = 2f64.powi(exp.max(min_exponent) - fraction_bits);
        let units = magnitude / step;
        if units.fract() == 0.5 {
            let midpoint = format!("{magnitude:.150}");
            let input = normalized_decimal(text)?;
            let midpoint = normalized_decimal(&midpoint)?;
            let compare = input.0.cmp(&midpoint.0).then_with(|| {
                input
                    .1
                    .iter()
                    .copied()
                    .chain(std::iter::repeat(b'0'))
                    .zip(midpoint.1.iter().copied().chain(std::iter::repeat(b'0')))
                    .take(input.1.len().max(midpoint.1.len()))
                    .find_map(|(a, b)| (a != b).then(|| a.cmp(&b)))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let corrected = match compare {
                std::cmp::Ordering::Less => units.floor(),
                std::cmp::Ordering::Greater => units.ceil(),
                std::cmp::Ordering::Equal => units.round_ties_even(),
            } * step;
            rounded = round(corrected.copysign(value), scalar);
        }
    }
    rounded.is_finite().then(|| encode(rounded, scalar))
}

// Scientific-notation exponent and significant decimal digits, with
// the leading zeros removed. A saturating exponent is sufficient here:
// the comparison is only needed when the binary64 parse found a midpoint.
fn normalized_decimal(text: &str) -> Option<(i64, Vec<u8>)> {
    let text = text.trim_start_matches(['+', '-']);
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let exponent = exponent.parse::<i64>().ok()?;
    let decimal = mantissa.find('.').unwrap_or(mantissa.len());
    let digits = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .collect::<Vec<_>>();
    let first = digits.iter().position(|&digit| digit != b'0')?;
    let scientific = exponent
        .saturating_add(decimal as i64)
        .saturating_sub(first as i64);
    Some((scientific, digits[first..].to_vec()))
}

fn encode(value: f32, scalar: Scalar) -> u16 {
    let bits = value.to_bits();
    if scalar == Scalar::BFloat16 {
        return (bits >> 16) as u16;
    }
    let sign = ((bits >> 16) & 0x8000) as u16;
    if value == 0.0 {
        return sign;
    }
    let exp = exponent(f64::from(value.abs()));
    let magnitude = value.abs();
    if exp < -14 {
        return sign | (f64::from(magnitude) * 2f64.powi(24)) as u16;
    }
    let biased = ((exp + 15) as u16) << 10;
    let fraction = ((bits >> 13) & 0x3ff) as u16;
    sign | biased | fraction
}

pub(crate) fn decode(bits: u16, scalar: Scalar) -> f32 {
    if scalar == Scalar::BFloat16 {
        return f32::from_bits(u32::from(bits) << 16);
    }
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exp = (bits >> 10) & 31;
    let fraction = bits & 1023;
    let magnitude = match exp {
        0 => f64::from(fraction) * 2f64.powi(-24),
        31 if fraction == 0 => f64::INFINITY,
        31 => f64::NAN,
        _ => f64::from(1024 + fraction) * 2f64.powi(i32::from(exp) - 25),
    };
    (sign * magnitude) as f32
}

/// Round the integer in integer space before widening to binary64. This
/// preserves a single rounding even when the source exceeds 53 bits.
pub(crate) fn from_integer(value: i128, scalar: Scalar) -> f32 {
    let (fraction_bits, _, _) = layout(scalar);
    let magnitude = value.unsigned_abs();
    let shift = (u128::BITS - magnitude.leading_zeros()).saturating_sub(fraction_bits as u32 + 1);
    let mut significand = magnitude >> shift;
    if shift != 0 {
        let remainder = magnitude - (significand << shift);
        let midpoint = 1u128 << (shift - 1);
        if remainder > midpoint || remainder == midpoint && significand & 1 == 1 {
            significand += 1;
        }
    }
    let rounded = significand as f64 * 2f64.powi(shift as i32);
    round(if value < 0 { -rounded } else { rounded }, scalar)
}
