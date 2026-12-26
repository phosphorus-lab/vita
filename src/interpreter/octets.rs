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

fn view(bytes: &[u8], start: i128, length: i128) -> Option<&[u8]> {
    let start = usize::try_from(start).ok()?;
    let length = usize::try_from(length).ok()?;
    bytes.get(start..start.checked_add(length)?)
}

fn find(source: &[u8], needle: &[u8]) -> Option<usize> {
    match needle {
        [] => Some(0),
        [byte] => source.iter().position(|value| value == byte),
        _ => source
            .windows(needle.len())
            .position(|window| window == needle),
    }
}

pub(super) fn evaluate(
    op: OctetOp,
    values: &mut [Value],
    span: Span,
) -> Result<Value, RuntimeError> {
    use Value::{Boolean, F32, F64, Integer, Octets, Text};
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
        (
            OctetOp::Find,
            [
                Octets(source),
                Integer(start),
                Integer(count),
                Octets(needle),
                Integer(from),
                Integer(size),
            ],
        ) => {
            let index = view(source, *start, *count)
                .zip(view(needle, *from, *size))
                .and_then(|(source, needle)| find(source, needle));
            Integer(index.map_or(u64::MAX as i128, |index| index as i128))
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
            // Use the evaluated operand's reference so its last use can update in place.
            let dest = &mut Rc::make_mut(data)[range];
            let word = *value as u64;
            if *little {
                dest.copy_from_slice(&word.to_le_bytes()[..*n as usize]);
            } else {
                dest.copy_from_slice(&word.to_be_bytes()[8 - *n as usize..]);
            }
            Octets(Rc::clone(data))
        }
        (OctetOp::ToText, [Octets(bytes)]) => {
            Text(Rc::from(std::str::from_utf8(bytes).unwrap_or("")))
        }
        (OctetOp::I8ToBits, [Integer(n)]) => Integer((*n as u8).into()),
        (OctetOp::I8FromBits, [Integer(n)]) => Integer((*n as i8).into()),
        (OctetOp::F32ToBits, [F32(n)]) => Integer(n.to_bits().into()),
        (OctetOp::F32FromBits, [Integer(n)]) => F32(f32::from_bits(*n as u32)),
        (OctetOp::F64ToBits, [F64(n)]) => Integer(n.to_bits().into()),
        (OctetOp::F64FromBits, [Integer(n)]) => F64(f64::from_bits(*n as u64)),
        _ => unreachable!("checked octets signature"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::{Interpreter, StackBudget};
    use std::{cell::RefCell, io, path::Path};

    fn result_payload(value: &Value) -> Value {
        let Value::CellMap(map, _) = value else {
            panic!("expected Result, got {value:?}");
        };
        map.borrow()[1].clone()
    }

    fn buffer_storage(value: &Value) -> Rc<[u8]> {
        let Value::CellMap(map, _) = value else {
            panic!("expected Buffer, got {value:?}");
        };
        let Value::Cell(cell, _) = map.borrow()[0].clone() else {
            panic!("expected a buffer storage cell");
        };
        let Value::Octets(data) = cell.borrow().clone() else {
            panic!("expected packed bytes");
        };
        data
    }

    #[test]
    fn public_write_reuses_unique_storage_and_detaches_shared_storage() {
        let program = crate::redesign_prepare::compile_path(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("main.vita"),
            "#stdlib::bytes; bytes::write_u16_be(bytes::new(4), 1, 258);",
            None,
            false,
        )
        .unwrap();
        let find = |name: &str| {
            program
                .functions
                .iter()
                .position(|function| {
                    function
                        .name
                        .rsplit_once(".#packed.")
                        .is_some_and(|(_, member)| member == name)
                })
                .unwrap_or_else(|| panic!("checked function {name} missing"))
        };
        let mut interpreter = Interpreter {
            program: &program,
            fuel: 10_000,
            worker_fuel: None,
            input: &mut io::empty(),
            output: &mut |_| {},
            observations: None,
            c_library: None,
            cli_host: None,
            auto_gpu: None,
            gpu_failed: false,
            current: program.entry,
            stack: StackBudget::current(),
            last_span: Span::new(1, 1),
        };
        let integer = |value| Value::Cell(Rc::new(RefCell::new(Value::Integer(value))), false);
        let make = |interpreter: &mut Interpreter<'_, '_>| {
            interpreter.call(find("new"), vec![integer(4)]).unwrap()
        };
        let write = |interpreter: &mut Interpreter<'_, '_>, buffer| {
            let result = interpreter
                .call(find("write_u16_be"), vec![buffer, integer(1), integer(258)])
                .unwrap();
            buffer_storage(&result_payload(&result))
        };

        let unique = make(&mut interpreter);
        let original_ptr = buffer_storage(&unique).as_ptr();
        let written = write(&mut interpreter, unique);
        assert_eq!(written.as_ptr(), original_ptr);
        assert_eq!(written.as_ref(), &[0, 1, 2, 0]);

        let original = make(&mut interpreter);
        let written = write(&mut interpreter, original.clone());
        let original = buffer_storage(&original);
        assert!(!Rc::ptr_eq(&written, &original));
        assert_eq!(written.as_ref(), &[0, 1, 2, 0]);
        assert_eq!(original.as_ref(), &[0, 0, 0, 0]);
    }
}
