use super::*;

impl Checker<'_, '_> {
    pub(super) fn c_text_call(
        &mut self,
        arguments: &[Expr],
        hosted: bool,
        binary: bool,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let [name, argument] = arguments else {
            return Err(Diagnostic::new(
                span,
                "a C text call takes a symbol name and a str",
            ));
        };
        let name = c_symbol_name(name, "text", span)?;
        let raw = matches!(name, "file_read_bytes_raw" | "file_handle_read_raw");
        if hosted && binary != raw {
            return Err(Diagnostic::new(
                span,
                "incorrect host reply type for this operation",
            ));
        }
        self.worker_effect(name);
        let value = self.scalar(argument, Some(Scalar::Str))?;
        Ok(expression(
            Type::Scalar(if binary { Scalar::Octets } else { Scalar::Str }),
            IrExpr::CTextCall {
                symbol: if hosted {
                    format!("{}{name}", ir::HOST_TEXT_PREFIX)
                } else {
                    format!("vita_text_{name}")
                },
                value: Box::new(value),
            },
            span,
        ))
    }

    pub(super) fn c_buffer_call(
        &mut self,
        arguments: &[Expr],
        writable: bool,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let [name, argument] = arguments else {
            return Err(Diagnostic::new(
                span,
                "a C buffer call takes a symbol name and an array",
            ));
        };
        self.worker_effect("C buffer callback");
        let name = c_symbol_name(name, "buffer", span)?;
        let (argument, shared) = unshare(argument);
        let (receiver, ty) = if writable && is_receiver_place(argument) {
            let (local, path, ty) = self.place(argument)?;
            (ir::CellReceiver::Place { local, path }, ty)
        } else {
            if writable && !shared {
                return Err(Diagnostic::new(
                    span,
                    "write_buffer needs an array binding, field or element for ordinary writeback",
                ));
            }
            let value = self.expr(argument, None)?;
            let ty = value.ty.clone();
            (ir::CellReceiver::Value(Box::new(value)), ty)
        };
        let element = match &ty {
            Type::CellArray(element, _) => match **element {
                Type::Cell(scalar)
                    if scalar.integer() || scalar.floating() && !scalar.narrow_float() =>
                {
                    Some(scalar)
                }
                _ => None,
            },
            _ => None,
        }
        .ok_or_else(|| {
            Diagnostic::new(span, "C buffers require a one-dimensional numeric array")
        })?;
        let callee = ir::ReceiverCallee::CBuffer {
            symbol: format!("vita_buffer_{element}_{name}"),
            element,
            writable,
        };
        Ok(expression(
            Type::Unit,
            IrExpr::CellMethodCall {
                callee,
                receiver,
                arguments: Vec::new(),
                shared,
            },
            span,
        ))
    }
}

fn c_symbol_name<'a>(value: &'a Expr, kind: &str, span: Span) -> Result<&'a str, Diagnostic> {
    let ExprKind::Literal(Literal::String(name)) = &value.kind else {
        return Err(Diagnostic::new(
            span,
            format!("the C {kind} symbol must be a string literal"),
        ));
    };
    if !ir::is_c_buffer_name(name) {
        return Err(Diagnostic::new(
            span,
            format!("the C {kind} symbol must be an ASCII C identifier"),
        ));
    }
    Ok(name)
}
