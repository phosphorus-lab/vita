//! Reference semantics for the bytes planet's private immutable storage.
use super::{RuntimeError, Value};
use crate::{
    diagnostic::{FailureKind, Span},
    ir::OctetOp,
};
use std::rc::Rc;

fn buffer(size: usize, span: Span) -> Result<Vec<u8>, RuntimeError> {
    let overflow = || RuntimeError::Failure {
        kind: FailureKind::Overflow,
        span,
    };
    if size > isize::MAX as usize - 8 {
        return Err(overflow());
    }
    let mut output = Vec::new();
    output.try_reserve_exact(size).map_err(|_| overflow())?;
    Ok(output)
}

pub(super) fn evaluate(op: OctetOp, values: &[Value], span: Span) -> Result<Value, RuntimeError> {
    use Value::{Boolean, Integer, Octets, Text};
    // Public wrappers report range errors before calling these kernels. At the ABI,
    // an invalid range returns zero (read) or an empty buffer (write/slice).
    let word_range = |offset: i128, width: i128, len: usize| {
        let end = usize::try_from(offset + width).ok()?;
        ((1..=8).contains(&width) && end <= len).then_some(offset as usize..end)
    };
    Ok(match (op, values) {
        (OctetOp::Zero, [Integer(n)]) => {
            let mut out = buffer(*n as usize, span)?;
            out.resize(*n as usize, 0);
            Octets(out.into())
        }
        (OctetOp::FromText, [Text(text)]) => Octets(Rc::from(text.as_bytes())),
        (OctetOp::FromHex, [Text(text)]) => {
            let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
            if !remainder.is_empty() {
                return Ok(Octets(Rc::from([])));
            }
            let mut out = buffer(pairs.len(), span)?;
            for pair in pairs {
                let Some((hi, lo)) = char::from(pair[0])
                    .to_digit(16)
                    .zip(char::from(pair[1]).to_digit(16))
                else {
                    return Ok(Octets(Rc::from([])));
                };
                out.push((hi * 16 + lo) as u8);
            }
            Octets(out.into())
        }
        (OctetOp::ToHex, [Octets(bytes)]) => {
            let mut out = buffer(
                bytes.len().checked_mul(2).ok_or(RuntimeError::Failure {
                    kind: FailureKind::Overflow,
                    span,
                })?,
                span,
            )?;
            const DIGITS: &[u8] = b"0123456789abcdef";
            for &byte in bytes.iter() {
                out.extend([DIGITS[(byte >> 4) as usize], DIGITS[(byte & 15) as usize]]);
            }
            Text(Rc::from(String::from_utf8(out).expect("hex is ASCII")))
        }
        (OctetOp::Len, [Octets(bytes)]) => Integer(bytes.len() as i128),
        (OctetOp::Slice, [Octets(bytes), Integer(from), Integer(to)]) => Octets(Rc::from(
            bytes.get(*from as usize..*to as usize).unwrap_or_default(),
        )),
        (OctetOp::Concat, [Octets(a), Octets(b)]) => {
            // Each descriptor is limited to isize::MAX - 8 bytes.
            let mut out = buffer(a.len() + b.len(), span)?;
            out.extend_from_slice(a);
            out.extend_from_slice(b);
            Octets(out.into())
        }
        (OctetOp::Read, [Octets(data), Integer(at), Integer(n), Boolean(little)]) => {
            let Some(range) = word_range(*at, *n, data.len()) else {
                return Ok(Integer(0));
            };
            let bytes = &data[range];
            let mut word = [0u8; 8];
            let value = if *little {
                word[..bytes.len()].copy_from_slice(bytes);
                u64::from_le_bytes(word)
            } else {
                word[8 - bytes.len()..].copy_from_slice(bytes);
                u64::from_be_bytes(word)
            };
            Integer(value.into())
        }
        (
            OctetOp::Write,
            [
                Octets(data),
                Integer(at),
                Integer(n),
                Integer(value),
                Boolean(little),
            ],
        ) => {
            let Some(range) = word_range(*at, *n, data.len()) else {
                return Ok(Octets(Rc::from([])));
            };
            let mut out = Rc::<[u8]>::clone(data);
            let dest = &mut Rc::make_mut(&mut out)[range];
            let word = *value as u64;
            if *little {
                dest.copy_from_slice(&word.to_le_bytes()[..*n as usize]);
            } else {
                dest.copy_from_slice(&word.to_be_bytes()[8 - *n as usize..]);
            }
            Octets(out)
        }
        (OctetOp::ToText, [Octets(bytes)]) => {
            Text(Rc::from(std::str::from_utf8(bytes).unwrap_or("")))
        }
        _ => unreachable!("checked octets signature"),
    })
}
