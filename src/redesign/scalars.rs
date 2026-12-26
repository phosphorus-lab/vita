use super::{integer, supported_scalar};
use crate::diagnostic::{Diagnostic, Span};
use crate::ir::{Expression, Scalar};

pub(super) fn float(
    raw: &str,
    context: Option<Scalar>,
    span: Span,
) -> Result<Expression, Diagnostic> {
    let explicit = ["bf16", "f16", "f128", "f32", "f64"]
        .into_iter()
        .find(|suffix| raw.ends_with(suffix));
    let (number, scalar) = if let Some(suffix) = explicit {
        let scalar = supported_scalar(suffix).ok_or_else(|| {
            Diagnostic::new(
                span,
                format!("floating-point type {suffix} is not implemented"),
            )
        })?;
        (&raw[..raw.len() - suffix.len()], scalar)
    } else {
        (
            raw,
            context
                .filter(|scalar| scalar.floating())
                .unwrap_or(Scalar::Float(32)),
        )
    };
    validate_separators(number, span)?;
    let number = number.replace('_', "");
    let invalid = || {
        let mut message = format!("invalid {scalar} literal");
        if explicit.is_none() && context.filter(|scalar| scalar.floating()).is_none() {
            message.push_str("; unsuffixed floats default to f32. Use an f64 suffix or type annotation for a wider range");
        }
        Diagnostic::new(span, message)
    };
    let bits = match scalar {
        ty if ty.narrow_float() => {
            i128::from(crate::half::parse_literal(&number, ty).ok_or_else(invalid)?)
        }
        Scalar::Float(32) => {
            let value = number.parse::<f32>().map_err(|_| invalid())?;
            if !value.is_finite() {
                return Err(invalid());
            }
            i128::from(value.to_bits())
        }
        Scalar::Float(64) => {
            let value = number.parse::<f64>().map_err(|_| invalid())?;
            if !value.is_finite() {
                return Err(invalid());
            }
            i128::from(value.to_bits())
        }
        Scalar::Float(128) => crate::quad::parse(&number).ok_or_else(invalid)?,
        _ => unreachable!("supported floating-point type"),
    };
    Ok(integer(bits, scalar, span))
}

pub(super) fn validate_separators(number: &str, span: Span) -> Result<(), Diagnostic> {
    let bytes = number.as_bytes();
    if bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'_'
            && (index == 0
                || index + 1 == bytes.len()
                || !bytes[index - 1].is_ascii_digit()
                || !bytes[index + 1].is_ascii_digit())
    }) {
        return Err(Diagnostic::new(
            span,
            "numeric separators must appear between digits",
        ));
    }
    Ok(())
}
