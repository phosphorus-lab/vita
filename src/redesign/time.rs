use super::*;
use crate::ir::TimeOp;
use crate::redesign_prepare::{
    CLOCK_GETTIME, CLOCK_NANOSLEEP, CLOCK_REQUIRE_RANGE, CLOCK_REQUIRE_READING,
};

const I64: Scalar = Scalar::Integer {
    bits: 64,
    signed: true,
};

impl Checker<'_, '_> {
    pub(super) fn time_call(
        &mut self,
        path: &[String],
        arguments: &[Expr],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let [name] = path else {
            return Ok(None);
        };
        let (op, parameters, ty): (_, &[_], _) = match name.as_str() {
            CLOCK_GETTIME => {
                self.worker_effect("clock read");
                (
                    TimeOp::GetTime,
                    &[I32],
                    array_type(Type::Scalar(I64), Some(3), span)?,
                )
            }
            CLOCK_NANOSLEEP => {
                self.worker_effect("clock sleep");
                (
                    TimeOp::NanoSleep,
                    &[I64, I64],
                    array_type(Type::Scalar(I64), Some(3), span)?,
                )
            }
            CLOCK_REQUIRE_READING => (TimeOp::RequireReading, &[Scalar::Bool], Type::Unit),
            CLOCK_REQUIRE_RANGE => (TimeOp::RequireRange, &[Scalar::Bool], Type::Unit),
            _ => return Ok(None),
        };
        if parameters.len() != arguments.len() {
            return Err(Diagnostic::new(span, "wrong number of time ABI arguments"));
        }
        let args = arguments
            .iter()
            .zip(parameters)
            .map(|(value, scalar)| self.scalar(value, Some(*scalar)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(expression(ty, IrExpr::Time { op, args }, span)))
    }
}
