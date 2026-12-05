use super::*;
use ir::PrimitiveOp;

impl Checker<'_, '_> {
    pub(super) fn primitive_call(
        &mut self,
        path: &[String],
        arguments: &[Expr],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let [target, name] = path else {
            return Ok(None);
        };
        if target == "str" && name == "format" {
            // The parser expands the literal template into string chunks and binding reads.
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
                args.push(self.scalar(argument, None)?);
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
                    "`{target}::parse` requires `Result<{target}, str>` with `Ok({target}), Err(str)` variants"
                ),
            ));
        }
        Ok(Some(expression(
            ty,
            IrExpr::Primitive {
                op: PrimitiveOp::Parse(target_type),
                args: vec![arg],
            },
            span,
        )))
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
        let (op, parameter, result) = match (scalar, name) {
            (ty, "abs") if ty.signed() || ty.floating() => (Abs, None, ty),
            (ty, "min") if ty.integer() => (Min, Some(ty), ty),
            (ty, "max") if ty.integer() => (Max, Some(ty), ty),
            (ty, "sqrt") if ty.floating() => (Sqrt, None, ty),
            (ty, "is_nan") if ty.floating() => (IsNan, None, Scalar::Bool),
            (ty, "is_finite") if ty.floating() => (IsFinite, None, Scalar::Bool),
            (Scalar::Char, "is_whitespace") => (IsWhitespace, None, Scalar::Bool),
            (Scalar::Char, "is_ascii_digit") => (IsAsciiDigit, None, Scalar::Bool),
            (Scalar::Str, "trim") => (Trim, None, Scalar::Str),
            (Scalar::Str, "contains") => (Contains, Some(Scalar::Str), Scalar::Bool),
            (Scalar::Str, "byte_len") => (ByteLen, None, Scalar::Usize),
            (Scalar::Str, "char_count") => (CharCount, None, Scalar::Usize),
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!("type `{scalar}` has no method `{name}`"),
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
        match (parameter, arguments) {
            (Some(ty), [argument]) => args.push(self.scalar(argument, Some(ty))?),
            (None, []) => (),
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "`{scalar}.{name}` expects {} argument(s), got {}",
                        usize::from(parameter.is_some()),
                        arguments.len()
                    ),
                ));
            }
        }
        Ok(expression(
            Type::Scalar(result),
            IrExpr::Primitive { op, args },
            span,
        ))
    }
}
