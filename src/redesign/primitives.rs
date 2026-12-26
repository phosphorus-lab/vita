use super::*;
use ir::{OctetOp, PrimitiveOp};
const U64: Scalar = Scalar::Integer {
    bits: 64,
    signed: false,
};
pub(crate) const OCTET_INTRINSICS: &[(&str, OctetOp, &[Scalar], Scalar)] = {
    use Scalar::{Bool, Octets, Str, Usize};
    const I64: Scalar = Scalar::Integer {
        bits: 64,
        signed: true,
    };
    &[
        ("zero", OctetOp::Zero, &[Usize], Octets),
        ("from_text", OctetOp::FromText, &[Str], Octets),
        ("from_hex", OctetOp::FromHex, &[Str], Octets),
        ("to_hex", OctetOp::ToHex, &[Octets], Str),
        ("len", OctetOp::Len, &[Octets], Usize),
        ("read", OctetOp::Read, &[Octets, Usize, Usize, Bool], U64),
        (
            "write",
            OctetOp::Write,
            &[Octets, Usize, Usize, U64, Bool],
            Octets,
        ),
        (
            "find",
            OctetOp::Find,
            &[Octets, Usize, Usize, Octets, Usize, Usize],
            Usize,
        ),
        ("slice", OctetOp::Slice, &[Octets, Usize, Usize], Octets),
        ("concat", OctetOp::Concat, &[Octets, Octets], Octets),
        ("to_text", OctetOp::ToText, &[Octets], Str),
        ("i8_to_bits", OctetOp::I8ToBits, &[I64], U64),
        ("i8_from_bits", OctetOp::I8FromBits, &[U64], I64),
        ("f32_to_bits", OctetOp::F32ToBits, &[Scalar::Float(32)], U64),
        (
            "f32_from_bits",
            OctetOp::F32FromBits,
            &[U64],
            Scalar::Float(32),
        ),
        ("f64_to_bits", OctetOp::F64ToBits, &[Scalar::Float(64)], U64),
        (
            "f64_from_bits",
            OctetOp::F64FromBits,
            &[U64],
            Scalar::Float(64),
        ),
    ]
};

impl Checker<'_, '_> {
    pub(super) fn primitive_call(
        &mut self,
        path: &[String],
        arguments: &[Expr],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        if let [symbol] = path
            && let Some(name) = symbol.strip_prefix("#octets.")
            && let Some(&(_, op, params, result)) = OCTET_INTRINSICS.iter().find(|p| p.0 == name)
        {
            if params.len() != arguments.len() {
                return Err(Diagnostic::new(
                    span,
                    format!("wrong argument count for octets::{name}"),
                ));
            }
            let args = arguments
                .iter()
                .zip(params)
                .map(|(arg, ty)| self.scalar(arg, Some(*ty)))
                .collect::<Result<_, _>>()?;
            return Ok(Some(expression(
                Type::Scalar(result),
                IrExpr::Primitive {
                    op: PrimitiveOp::Octets(op),
                    args,
                },
                span,
            )));
        }
        if path == [crate::redesign_prepare::NORMALIZE_HEX] {
            let [argument] = arguments else {
                return Err(Diagnostic::new(span, "hex normalization expects one str"));
            };
            let value = self.scalar(argument, Some(Scalar::Str))?;
            return Ok(Some(expression(
                Type::Scalar(Scalar::Str),
                IrExpr::Primitive {
                    op: PrimitiveOp::NormalizeHex,
                    args: vec![value],
                },
                span,
            )));
        }
        let [target, name] = path else {
            return Ok(None);
        };
        if target == "char" && matches!(name.as_str(), "from_ascii" | "from_scalar") {
            let [argument] = arguments else {
                return Err(Diagnostic::new(
                    span,
                    format!("char::{name} expects one usize argument"),
                ));
            };
            let byte = self.scalar(argument, Some(Scalar::Usize))?;
            return Ok(Some(expression(
                Type::Scalar(Scalar::Char),
                IrExpr::Primitive {
                    op: if name == "from_ascii" {
                        PrimitiveOp::CharFromAscii
                    } else {
                        PrimitiveOp::CharFromScalar
                    },
                    args: vec![byte],
                },
                span,
            )));
        }
        if target == "str" && matches!(name.as_str(), "slice" | "replace") {
            let [first, second, third] = arguments else {
                let message = if name == "slice" {
                    "str::slice expects a str and two usize byte offsets"
                } else {
                    "str::replace expects three str arguments"
                };
                return Err(Diagnostic::new(span, message));
            };
            let (op, parameter) = if name == "slice" {
                (PrimitiveOp::TextSlice, Scalar::Usize)
            } else {
                (PrimitiveOp::TextReplace, Scalar::Str)
            };
            let args = vec![
                self.scalar(first, Some(Scalar::Str))?,
                self.scalar(second, Some(parameter))?,
                self.scalar(third, Some(parameter))?,
            ];
            return Ok(Some(expression(
                Type::Scalar(Scalar::Str),
                IrExpr::Primitive { op, args },
                span,
            )));
        }
        if target == "str" && name == "format" {
            // The parser expands the template into string chunks, binding reads and positional expressions.
            if arguments.is_empty() {
                return Ok(Some(expression(
                    Type::Scalar(Scalar::Str),
                    IrExpr::Text(String::new()),
                    span,
                )));
            }
            if let [literal] = arguments
                && matches!(literal.kind, ExprKind::Literal(Literal::String(_)))
            {
                return self.scalar(literal, Some(Scalar::Str)).map(Some);
            }
            let mut args = Vec::with_capacity(arguments.len());
            for argument in arguments {
                let value = self.scalar(argument, None)?;
                if super::expression_terminates(&value) {
                    return Ok(Some(self.diverging_call(None, args, value, span)));
                }
                if value.ty.scalar() == Some(Scalar::Octets) {
                    return Err(Diagnostic::new(
                        span,
                        "format binary data with bytes::to_hex",
                    ));
                }
                args.push(value);
            }
            return Ok(Some(expression(
                Type::Scalar(Scalar::Str),
                IrExpr::Primitive {
                    op: PrimitiveOp::Format,
                    args,
                },
                span,
            )));
        }
        let Some(target_type) = supported_scalar(target)
            .filter(|ty| ty.integer() || ty.floating() || matches!(ty, Scalar::Bool))
        else {
            return Ok(None);
        };
        if matches!(target_type, Scalar::Float(32 | 64))
            && matches!(name.as_str(), "from_bits" | "to_bits")
        {
            let [argument] = arguments else {
                return Err(Diagnostic::new(
                    span,
                    format!("`{target}::{name}` expects one argument"),
                ));
            };
            let bits = Scalar::Integer {
                bits: target_type.bits(),
                signed: false,
            };
            let (source, result) = if name == "from_bits" {
                (bits, target_type)
            } else {
                (target_type, bits)
            };
            let value = self.scalar(argument, Some(source))?;
            return Ok(Some(expression(
                Type::Scalar(result),
                IrExpr::Primitive {
                    op: PrimitiveOp::FloatBitcast,
                    args: vec![value],
                },
                span,
            )));
        }
        if name == "from" && target_type.floating() && target_type != Scalar::Float(128) {
            let [argument] = arguments else {
                return Err(Diagnostic::new(
                    span,
                    format!("`{target}::from` expects one numeric argument"),
                ));
            };
            let value = self.scalar(argument, None)?;
            if expression_terminates(&value) {
                return Ok(Some(value));
            }
            let source = value.ty.scalar().unwrap();
            if !(source.integer() || source.floating()) || source == Scalar::Float(128) {
                return Err(Diagnostic::new(
                    span,
                    "float conversion requires an integer, f16, bf16, f32 or f64",
                ));
            }
            return Ok(Some(expression(
                Type::Scalar(target_type),
                IrExpr::Primitive {
                    op: PrimitiveOp::FloatConvert(target_type),
                    args: vec![value],
                },
                span,
            )));
        }
        if name == "from" && target_type.integer() {
            let [argument] = arguments else {
                return Err(Diagnostic::new(
                    span,
                    format!("`{target}::from` expects one numeric argument"),
                ));
            };
            let value = self.scalar(argument, None)?;
            if expression_terminates(&value) {
                return Ok(Some(value));
            }
            let source = value.ty.scalar().unwrap();
            if !(source.integer() || source.floating()) || source == Scalar::Float(128) {
                return Err(Diagnostic::new(
                    span,
                    format!("`{target}::from` expects an integer, f16, bf16, f32 or f64"),
                ));
            }
            return Ok(Some(expression(
                Type::Scalar(target_type),
                IrExpr::Primitive {
                    op: PrimitiveOp::IntegerConvert(target_type),
                    args: vec![value],
                },
                span,
            )));
        }
        if target_type.integer() {
            let operation = match name.as_str() {
                "checked_add" => Some(Binary::Add),
                "checked_sub" | "checked_neg" => Some(Binary::Subtract),
                "checked_mul" => Some(Binary::Multiply),
                "checked_div" => Some(Binary::Divide),
                "checked_rem" => Some(Binary::Remainder),
                _ => None,
            };
            if let Some(operation) = operation {
                let negation = name == "checked_neg";
                let arity = if negation { 1 } else { 2 };
                if arguments.len() != arity {
                    return Err(Diagnostic::new(
                        span,
                        format!("`{target}::{name}` expects {arity} argument(s) of type {target}"),
                    ));
                }
                let mut args = Vec::with_capacity(2);
                if negation {
                    args.push(integer(0, target_type, span));
                }
                for argument in arguments {
                    let value = self.scalar(argument, Some(target_type))?;
                    if expression_terminates(&value) {
                        return Ok(Some(self.diverging_call(None, args, value, span)));
                    }
                    args.push(value);
                }
                let ty = self.scalar_result_type(target, target_type, name, span)?;
                return Ok(Some(expression(
                    ty,
                    IrExpr::Primitive {
                        op: PrimitiveOp::CheckedArithmetic(operation),
                        args,
                    },
                    span,
                )));
            }
        }
        if name != "parse" {
            return Ok(None);
        }
        let [argument] = arguments else {
            return Err(Diagnostic::new(
                span,
                format!("`{target}::parse` expects one argument of type str"),
            ));
        };
        let arg = self.scalar(argument, Some(Scalar::Str))?;
        let ty = self.scalar_result_type(target, target_type, name, span)?;
        Ok(Some(expression(
            ty,
            IrExpr::Primitive {
                op: PrimitiveOp::Parse(target_type),
                args: vec![arg],
            },
            span,
        )))
    }

    fn scalar_result_type(
        &mut self,
        target: &str,
        target_type: Scalar,
        name: &str,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let scalar_type = |name: &str| ast::Type::Named {
            path: vec![name.into()],
            args: Vec::new(),
        };
        let result = ast::Type::Named {
            path: vec!["Result".into()],
            args: vec![scalar_type(target), scalar_type("str")],
        };
        let ty = self.compiler.annotation(&result, &HashMap::new(), span)?;
        if !matches!(&ty, Type::CellEnum { variants, .. } if variants.as_slice()
            == [("Ok".into(), Some(Type::Scalar(target_type))),
                ("Err".into(), Some(Type::Scalar(Scalar::Str)))])
        {
            return Err(Diagnostic::new(
                span,
                format!(
                    "`{target}::{name}` requires `Result<{target}, str>` with `Ok({target}), Err(str)` variants"
                ),
            ));
        }
        Ok(ty)
    }

    pub(super) fn primitive_method(
        &mut self,
        receiver: MethodReceiver,
        scalar: Scalar,
        name: &str,
        arguments: &[Expr],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        use PrimitiveOp::*;
        let (op, parameters, result) = match (scalar, name) {
            (Scalar::Float(bits @ (32 | 64)), "to_bits") => (
                FloatBitcast,
                vec![],
                Scalar::Integer {
                    bits,
                    signed: false,
                },
            ),
            (ty, "abs") if ty.signed() || ty.floating() => (Abs, vec![], ty),
            (ty, "min") if ty.integer() => (Min, vec![ty], ty),
            (ty, "max") if ty.integer() => (Max, vec![ty], ty),
            (ty, "sqrt") if ty.floating() => (Sqrt, vec![], ty),
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "exp") => {
                (FloatMath(ir::FloatMath::Exp), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "ln") => {
                (FloatMath(ir::FloatMath::Ln), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "log2") => {
                (FloatMath(ir::FloatMath::Log2), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "log10") => {
                (FloatMath(ir::FloatMath::Log10), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "sin") => {
                (FloatMath(ir::FloatMath::Sin), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "cos") => {
                (FloatMath(ir::FloatMath::Cos), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "tan") => {
                (FloatMath(ir::FloatMath::Tan), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "asin") => {
                (FloatMath(ir::FloatMath::Asin), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "acos") => {
                (FloatMath(ir::FloatMath::Acos), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "atan") => {
                (FloatMath(ir::FloatMath::Atan), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "sinh") => {
                (FloatMath(ir::FloatMath::Sinh), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "cosh") => {
                (FloatMath(ir::FloatMath::Cosh), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "tanh") => {
                (FloatMath(ir::FloatMath::Tanh), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "floor") => {
                (FloatMath(ir::FloatMath::Floor), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "ceil") => {
                (FloatMath(ir::FloatMath::Ceil), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "round") => {
                (FloatMath(ir::FloatMath::Round), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "trunc") => {
                (FloatMath(ir::FloatMath::Trunc), vec![], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "pow") => {
                (FloatMath(ir::FloatMath::Pow), vec![ty], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "atan2") => {
                (FloatMath(ir::FloatMath::Atan2), vec![ty], ty)
            }
            (ty @ (Scalar::Float(16 | 32 | 64) | Scalar::BFloat16), "hypot") => {
                (FloatMath(ir::FloatMath::Hypot), vec![ty], ty)
            }
            (ty, "is_nan") if ty.floating() => (IsNan, vec![], Scalar::Bool),
            (ty, "is_finite") if ty.floating() => (IsFinite, vec![], Scalar::Bool),
            (Scalar::Char, "is_whitespace") => (IsWhitespace, vec![], Scalar::Bool),
            (Scalar::Char, "is_ascii_digit") => (IsAsciiDigit, vec![], Scalar::Bool),
            (Scalar::Str, "slice") => (TextSlice, vec![Scalar::Usize, Scalar::Usize], Scalar::Str),
            (Scalar::Str, "lower") => (Lower, vec![], Scalar::Str),
            (Scalar::Str, "upper") => (Upper, vec![], Scalar::Str),
            (Scalar::Str, "trim") => (Trim, vec![], Scalar::Str),
            (Scalar::Str, "contains") => (Contains, vec![Scalar::Str], Scalar::Bool),
            (Scalar::Str, "check_offset") => (TextCheckOffset, vec![Scalar::Usize], Scalar::Usize),
            (Scalar::Str, "byte_at") => (ByteAt, vec![Scalar::Usize], Scalar::Usize),
            (Scalar::Str, "byte_len") => (ByteLen, vec![], Scalar::Usize),
            (Scalar::Str, "char_count") => (CharCount, vec![], Scalar::Usize),
            _ => {
                return Err(Diagnostic::new(
                    span,
                    if scalar == Scalar::Str
                        && matches!(name, "split" | "before" | "after" | "starts" | "ends")
                    {
                        format!(
                            "type `str` has no method `{name}` in scope; import `#stdlib::string;`"
                        )
                    } else {
                        format!("type `{scalar}` has no method `{name}`")
                    },
                ));
            }
        };
        if receiver.shared {
            return Err(Diagnostic::new(
                span,
                format!("primitive method `{name}` does not take a shared receiver"),
            ));
        }
        let receiver = read(self.read_receiver(receiver, span));
        if expression_terminates(&receiver) {
            return Ok(receiver);
        }
        let mut args = vec![receiver];
        if arguments.len() != parameters.len() {
            return Err(Diagnostic::new(
                span,
                format!(
                    "`{scalar}.{name}` expects {} argument(s), got {}",
                    parameters.len(),
                    arguments.len()
                ),
            ));
        }
        for (argument, parameter) in arguments.iter().zip(parameters) {
            args.push(self.scalar(argument, Some(parameter))?);
        }
        Ok(expression(
            Type::Scalar(result),
            IrExpr::Primitive { op, args },
            span,
        ))
    }
}
