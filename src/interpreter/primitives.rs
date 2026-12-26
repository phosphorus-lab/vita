use super::{RuntimeError, Value, checked, result_value};
use crate::diagnostic::Span;
use crate::ir::{Expression, PrimitiveOp, Scalar};
use crate::quad;
use std::fmt::Write;
use std::rc::Rc;

macro_rules! float_math {
    ($op:expr, $value:expr, $rhs:expr) => {
        match $op {
            crate::ir::FloatMath::Exp => $value.exp(),
            crate::ir::FloatMath::Ln => $value.ln(),
            crate::ir::FloatMath::Log2 => $value.log2(),
            crate::ir::FloatMath::Log10 => $value.log10(),
            crate::ir::FloatMath::Sin => $value.sin(),
            crate::ir::FloatMath::Cos => $value.cos(),
            crate::ir::FloatMath::Tan => $value.tan(),
            crate::ir::FloatMath::Asin => $value.asin(),
            crate::ir::FloatMath::Acos => $value.acos(),
            crate::ir::FloatMath::Atan => $value.atan(),
            crate::ir::FloatMath::Sinh => $value.sinh(),
            crate::ir::FloatMath::Cosh => $value.cosh(),
            crate::ir::FloatMath::Tanh => $value.tanh(),
            crate::ir::FloatMath::Floor => $value.floor(),
            crate::ir::FloatMath::Ceil => $value.ceil(),
            crate::ir::FloatMath::Round => $value.round(),
            crate::ir::FloatMath::Trunc => $value.trunc(),
            crate::ir::FloatMath::Pow => $value.powf($rhs),
            crate::ir::FloatMath::Atan2 => $value.atan2($rhs),
            crate::ir::FloatMath::Hypot => $value.hypot($rhs),
        }
    };
}

pub(super) fn evaluate(
    op: PrimitiveOp,
    args: &[Expression],
    values: &mut [Value],
    span: Span,
) -> Result<Value, RuntimeError> {
    use PrimitiveOp::*;
    if op == FloatBitcast {
        return Ok(match values[0] {
            Value::F32(value) => Value::Integer(i128::from(value.to_bits())),
            Value::F64(value) => Value::Integer(i128::from(value.to_bits())),
            Value::Integer(value) if args[0].ty.scalar().unwrap().bits() == 32 => {
                Value::F32(f32::from_bits(value as u32))
            }
            Value::Integer(value) => Value::F64(f64::from_bits(value as u64)),
            _ => unreachable!("checked float bitcast"),
        });
    }
    if let FloatConvert(target) = op {
        if let Value::Integer(value) = values[0] {
            return Ok(match target {
                ty if ty.narrow_float() => Value::Half(crate::half::from_integer(value, ty)),
                Scalar::Float(32) => Value::F32(value as f32),
                Scalar::Float(64) => Value::F64(value as f64),
                _ => unreachable!("checked float target"),
            });
        }
        let wide = match values[0] {
            Value::Half(value) | Value::F32(value) => f64::from(value),
            Value::F64(value) => value,
            _ => unreachable!("checked float conversion"),
        };
        return Ok(match target {
            ty if ty.narrow_float() => Value::Half(crate::half::round(wide, ty)),
            Scalar::Float(32) => Value::F32(wide as f32),
            Scalar::Float(64) => Value::F64(wide),
            _ => unreachable!("checked float target"),
        });
    }
    if let IntegerConvert(scalar) = op {
        let value = match values[0] {
            Value::Integer(value) => Some(value),
            Value::Half(value) | Value::F32(value) => float_to_integer(f64::from(value), scalar),
            Value::F64(value) => float_to_integer(value, scalar),
            _ => unreachable!("checked integer conversion"),
        };
        return super::checked(value, scalar, span).map(Value::Integer);
    }
    if let Octets(op) = op {
        return super::octets::evaluate(op, values, span);
    }
    if let ArrayExtent(axis) = op {
        let Value::CellMap(map, _) = &values[0] else {
            unreachable!("checked array")
        };
        let length = super::dimensions(map.clone())
            .nth(axis)
            .expect("checked array axis");
        return Ok(Value::Integer(length as i128));
    }
    if let InitializeEmptyExtent(axis) = op {
        let array = std::mem::replace(&mut values[0], Value::Unit);
        let Value::CellMap(map, _) = &array else {
            unreachable!("checked array")
        };
        if let super::CellMapStorage::EmptyArray { inner_lengths } =
            Rc::make_mut(&mut map.borrow_mut())
        {
            inner_lengths[axis] = values[1].integer() as usize;
        }
        return Ok(array);
    }
    Ok(match (op, &*values) {
        (Format, values) => {
            let mut text = String::new();
            for value in values {
                write!(text, "{value}").expect("writing into a String cannot fail");
            }
            Value::Text(Rc::from(text))
        }
        (Parse(scalar), [Value::Text(text)]) => {
            result_value(parse(scalar, text).ok_or("invalid input"))
        }
        (CheckedArithmetic(operation), [Value::Integer(left), Value::Integer(right)]) => {
            let scalar = args[0].ty.scalar().expect("checked integer operand");
            match super::arithmetic(operation, *left, *right, scalar, span) {
                Ok(value) => result_value(Ok(Value::Integer(value))),
                Err(RuntimeError::Failure { kind, .. }) => result_value(Err(kind.message())),
                Err(error) => return Err(error),
            }
        }
        (Abs, [Value::Integer(value)]) => {
            let scalar = args[0].ty.scalar().expect("checked abs operand");
            Value::Integer(checked(value.checked_abs(), scalar, span)?)
        }
        (Abs, [Value::Half(value)]) => Value::Half(value.abs()),
        (Abs, [Value::F32(value)]) => Value::F32(value.abs()),
        (Abs, [Value::F64(value)]) => Value::F64(value.abs()),
        (Abs, [Value::F128(value)]) => Value::F128(value & i128::MAX),
        (Min, [Value::Integer(left), Value::Integer(right)]) => Value::Integer(*left.min(right)),
        (Max, [Value::Integer(left), Value::Integer(right)]) => Value::Integer(*left.max(right)),
        (Sqrt, [Value::Half(value)]) => Value::Half(crate::half::round(
            f64::from(*value).sqrt(),
            args[0].ty.scalar().unwrap(),
        )),
        (Sqrt, [Value::F32(value)]) => Value::F32(value.sqrt()),
        (Sqrt, [Value::F64(value)]) => Value::F64(value.sqrt()),
        (Sqrt, [Value::F128(value)]) => Value::F128(quad::sqrt(*value)),
        (FloatMath(op), [Value::Half(value), rest @ ..]) => {
            let rhs = match rest {
                [Value::Half(value)] => f64::from(*value),
                [] => 0.0,
                _ => unreachable!(),
            };
            Value::Half(crate::half::round(
                float_math!(op, f64::from(*value), rhs),
                args[0].ty.scalar().unwrap(),
            ))
        }
        (FloatMath(op), [Value::F32(value), rest @ ..]) => {
            let rhs = match rest {
                [Value::F32(v)] => *v,
                [] => 0.0,
                _ => unreachable!(),
            };
            Value::F32(float_math!(op, *value, rhs))
        }
        (FloatMath(op), [Value::F64(value), rest @ ..]) => {
            let rhs = match rest {
                [Value::F64(v)] => *v,
                [] => 0.0,
                _ => unreachable!(),
            };
            Value::F64(float_math!(op, *value, rhs))
        }
        (IsNan, [Value::Half(value)]) => Value::Boolean(value.is_nan()),
        (IsNan, [Value::F32(value)]) => Value::Boolean(value.is_nan()),
        (IsNan, [Value::F64(value)]) => Value::Boolean(value.is_nan()),
        (IsNan, [Value::F128(value)]) => Value::Boolean(quad::is_nan(*value)),
        (IsFinite, [Value::Half(value)]) => Value::Boolean(value.is_finite()),
        (IsFinite, [Value::F32(value)]) => Value::Boolean(value.is_finite()),
        (IsFinite, [Value::F64(value)]) => Value::Boolean(value.is_finite()),
        (IsFinite, [Value::F128(value)]) => Value::Boolean(quad::is_finite(*value)),
        (IsWhitespace, [Value::Character(value)]) => Value::Boolean(value.is_whitespace()),
        (CharFromAscii, [Value::Integer(byte)]) => {
            let n = u8::try_from(*byte)
                .ok()
                .filter(u8::is_ascii)
                .ok_or(RuntimeError::Failure {
                    kind: crate::diagnostic::FailureKind::InvalidAscii,
                    span,
                })?;
            Value::Character(char::from(n))
        }
        (CharFromScalar, [Value::Integer(value)]) => {
            let character = u32::try_from(*value).ok().and_then(char::from_u32).ok_or(
                RuntimeError::Failure {
                    kind: crate::diagnostic::FailureKind::InvalidUnicodeScalar,
                    span,
                },
            )?;
            Value::Character(character)
        }
        (CharUtf8Width, [Value::Character(ch)]) => Value::Integer(ch.len_utf8() as i128),
        (TextCharAt | TextCharAtByte, [Value::Text(text), Value::Integer(index)]) => {
            Value::Character(
                (if op == TextCharAtByte {
                    text.get(*index as usize..)
                        .and_then(|tail| tail.chars().next())
                } else {
                    text.chars().nth(*index as usize)
                })
                .ok_or(RuntimeError::Failure {
                    kind: crate::diagnostic::FailureKind::Bounds,
                    span,
                })?,
            )
        }
        (
            TextSlice | TextCharSlice { .. },
            [Value::Text(text), Value::Integer(from), Value::Integer(to)],
        ) => {
            let (from, to) = (*from as usize, *to as usize);
            let slice = if let TextCharSlice { inclusive } = op {
                to.checked_sub(from).and_then(|width| {
                    let width = width.checked_add(usize::from(inclusive))?;
                    let start = char_offset(text, from)?;
                    let tail = &text[start..];
                    Some(&tail[..char_offset(tail, width)?])
                })
            } else {
                text.get(from..to)
            }
            .ok_or(RuntimeError::Failure {
                kind: if matches!(op, TextCharSlice { .. }) {
                    crate::diagnostic::FailureKind::Bounds
                } else {
                    crate::diagnostic::FailureKind::InvalidUtf8Slice
                },
                span,
            })?;
            Value::Text(if slice.len() == text.len() {
                Rc::clone(text)
            } else {
                Rc::from(slice)
            })
        }
        (
            TextReplace,
            [
                Value::Text(text),
                Value::Text(pattern),
                Value::Text(replacement),
            ],
        ) => Value::Text(
            if pattern.is_empty() || pattern == replacement || !text.contains(pattern.as_ref()) {
                Rc::clone(text)
            } else {
                Rc::from(text.replace(pattern.as_ref(), replacement))
            },
        ),
        (TextCheckOffset, [Value::Text(text), Value::Integer(offset)]) => {
            if *offset > text.len() as i128 {
                return Err(RuntimeError::Failure {
                    kind: crate::diagnostic::FailureKind::InvalidSearchOffset,
                    span,
                });
            }
            Value::Integer(*offset)
        }
        (IsAsciiDigit, [Value::Character(value)]) => Value::Boolean(value.is_ascii_digit()),
        (Lower, [Value::Text(value)]) => Value::Text(Rc::from(value.to_lowercase())),
        (Upper, [Value::Text(value)]) => Value::Text(Rc::from(value.to_uppercase())),
        (Trim, [Value::Text(value)]) => {
            let trimmed = value.trim();
            Value::Text(if trimmed.len() == value.len() {
                Rc::clone(value)
            } else {
                Rc::from(trimmed)
            })
        }
        (Contains, [Value::Text(text), Value::Text(needle)]) => {
            Value::Boolean(text.contains(needle.as_ref()))
        }
        (ByteAt, [Value::Text(text), Value::Integer(index)]) => {
            let byte = usize::try_from(*index)
                .ok()
                .and_then(|i| text.as_bytes().get(i))
                .ok_or(RuntimeError::Failure {
                    kind: crate::diagnostic::FailureKind::Bounds,
                    span,
                })?;
            Value::Integer(i128::from(*byte))
        }
        (NormalizeHex, [Value::Text(value)]) => Value::Text(normalize_hex(value)),
        (ByteLen, [Value::Text(value)]) => Value::Integer(value.len() as i128),
        (CharCount, [Value::Text(value)]) => Value::Integer(value.chars().count() as i128),
        _ => unreachable!("checked primitive operands"),
    })
}

#[cfg(vita_host_stdlib)]
fn normalize_hex(input: &str) -> Rc<str> {
    unsafe extern "C" {
        fn __vita_bytes_normalize_interpreter(
            input: *const u8,
            length: usize,
            output: *mut u8,
        ) -> bool;
    }
    let mut normalized = vec![0; input.len()];
    // Both spans are valid for the length provided, and the bootstrap only
    // writes lowercase ASCII hex into the destination when it returns true.
    if unsafe {
        __vita_bytes_normalize_interpreter(input.as_ptr(), input.len(), normalized.as_mut_ptr())
    } {
        Rc::from(String::from_utf8(normalized).expect("normalization only writes ASCII hex"))
    } else {
        Rc::from("-")
    }
}

#[cfg(not(vita_host_stdlib))]
fn normalize_hex(input: &str) -> Rc<str> {
    if input.len().is_multiple_of(2) && input.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Rc::from(input.to_ascii_lowercase())
    } else {
        Rc::from("-")
    }
}

fn parse(scalar: Scalar, text: &str) -> Option<Value> {
    match scalar {
        Scalar::Bool => text.parse().ok().map(Value::Boolean),
        ty if ty.narrow_float() && decimal_float(text) => crate::half::parse_literal(text, ty)
            .map(|bits| Value::Half(crate::half::decode(bits, ty))),
        Scalar::Float(bits) if decimal_float(text) => match bits {
            32 => text
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Value::F32),
            64 => text
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Value::F64),
            128 => quad::parse(text).map(Value::F128),
            _ => unreachable!("checked float width"),
        },
        scalar if scalar.integer() && (scalar.signed() || !text.starts_with('-')) => text
            .parse()
            .ok()
            .filter(|value| scalar.fits(*value))
            .map(Value::Integer),
        _ => None,
    }
}

fn decimal_float(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = unsigned
        .split_once(['e', 'E'])
        .map_or((unsigned, None), |(mantissa, exponent)| {
            (mantissa, Some(exponent))
        });
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    (!integer.is_empty() || !fraction.is_empty())
        && digits(integer)
        && digits(fraction)
        && exponent.is_none_or(|exponent| {
            let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            !exponent.is_empty() && digits(exponent)
        })
}

fn char_offset(text: &str, index: usize) -> Option<usize> {
    text.char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .nth(index)
}

// Accept only a representable integer after truncation. In particular,
// comparing against the exclusive power-of-two upper bound avoids
// rounding i128::MAX upward when translating that bound to a float.
fn float_to_integer(value: f64, target: Scalar) -> Option<i128> {
    let truncated = value.trunc();
    let upper = 2f64.powi(target.bits() as i32 - i32::from(target.signed()));
    let lower = if target.signed() { -upper } else { 0.0 };
    (truncated >= lower && truncated < upper).then_some(truncated as i128)
}
