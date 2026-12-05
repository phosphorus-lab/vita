use super::*;

impl Checker<'_, '_> {
    pub(super) fn sync_call(
        &mut self,
        arguments: &[Expr],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if arguments.len() != 8 {
            return Err(Diagnostic::new(span, "expected eight sync ABI arguments"));
        }
        let scalar = Scalar::Integer {
            bits: 64,
            signed: true,
        };
        let ty = array_type(Type::Scalar(scalar), Some(4), span)?;
        let args = arguments
            .iter()
            .map(|value| self.scalar(value, Some(scalar)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(expression(ty, IrExpr::Sync { args }, span))
    }
}
