use super::{RuntimeError, Value, checked, result_value};
use crate::diagnostic::Span;
use crate::ir::{Expression, PrimitiveOp, Scalar};
use crate::quad;
use std::fmt::Write;
use std::rc::Rc;

pub(super) fn evaluate(
    op: PrimitiveOp,
    args: &[Expression],
    values: &[Value],
    span: Span,
) -> Result<Value, RuntimeError> {
    use PrimitiveOp::*;
    Ok(match (op, values) {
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
        (Abs, [Value::Integer(value)]) => {
            let scalar = args[0].ty.scalar().expect("checked abs operand");
            Value::Integer(checked(value.checked_abs(), scalar, span)?)
        }
        (Abs, [Value::F32(value)]) => Value::F32(value.abs()),
        (Abs, [Value::F64(value)]) => Value::F64(value.abs()),
        (Abs, [Value::F128(value)]) => Value::F128(value & i128::MAX),
        (Min, [Value::Integer(left), Value::Integer(right)]) => Value::Integer(*left.min(right)),
        (Max, [Value::Integer(left), Value::Integer(right)]) => Value::Integer(*left.max(right)),
        (Sqrt, [Value::F32(value)]) => Value::F32(value.sqrt()),
        (Sqrt, [Value::F64(value)]) => Value::F64(value.sqrt()),
        (Sqrt, [Value::F128(value)]) => Value::F128(quad::sqrt(*value)),
        (IsNan, [Value::F32(value)]) => Value::Boolean(value.is_nan()),
        (IsNan, [Value::F64(value)]) => Value::Boolean(value.is_nan()),
        (IsNan, [Value::F128(value)]) => Value::Boolean(quad::is_nan(*value)),
        (IsFinite, [Value::F32(value)]) => Value::Boolean(value.is_finite()),
        (IsFinite, [Value::F64(value)]) => Value::Boolean(value.is_finite()),
        (IsFinite, [Value::F128(value)]) => Value::Boolean(quad::is_finite(*value)),
        (IsWhitespace, [Value::Character(value)]) => Value::Boolean(value.is_whitespace()),
        (IsAsciiDigit, [Value::Character(value)]) => Value::Boolean(value.is_ascii_digit()),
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
        (ByteLen, [Value::Text(value)]) => Value::Integer(value.len() as i128),
        (CharCount, [Value::Text(value)]) => Value::Integer(value.chars().count() as i128),
        _ => unreachable!("checked primitive operands"),
    })
}

fn parse(scalar: Scalar, text: &str) -> Option<Value> {
    match scalar {
        Scalar::Bool => text.parse().ok().map(Value::Boolean),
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
