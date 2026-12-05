use super::*;
use crate::redesign_prepare::{STORAGE_CLONE, STORAGE_COPY, STORAGE_SAME};
use ir::StorageOp;

impl Checker<'_, '_> {
    pub(super) fn storage_call(
        &mut self,
        path: &[String],
        arguments: &[Expr],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let [name] = path else { return Ok(None) };
        let op = match name.as_str() {
            STORAGE_COPY => StorageOp::Copy,
            STORAGE_CLONE => StorageOp::Clone,
            STORAGE_SAME => StorageOp::Same,
            _ => return Ok(None),
        };
        let count = if op == StorageOp::Same { 2 } else { 1 };
        if arguments.len() != count {
            return Err(Diagnostic::new(
                span,
                format!("storage operation requires {count} operands"),
            ));
        }
        let mut args = Vec::with_capacity(count);
        for expr in arguments {
            let arg = self.expr(expr, None)?;
            if expression_terminates(&arg) {
                args.push(arg);
                return Ok(Some(expression(
                    Type::Unit,
                    IrExpr::Storage { op, args },
                    span,
                )));
            }
            if arg.ty == Type::Unit {
                return Err(Diagnostic::new(span, "storage operations require a value"));
            }
            args.push(cell(arg, false));
        }
        let ty = if op == StorageOp::Same {
            Type::Scalar(Scalar::Bool)
        } else {
            args[0].ty.clone()
        };
        Ok(Some(expression(ty, IrExpr::Storage { op, args }, span)))
    }
}
