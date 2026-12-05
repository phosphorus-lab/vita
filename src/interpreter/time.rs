use super::*;
use crate::ir::TimeOp;

impl Interpreter<'_, '_> {
    pub(super) fn time(
        &mut self,
        op: TimeOp,
        args: &[Expression],
        locals: &mut [Option<Value>],
        span: Span,
    ) -> Result<Value, EvalExit> {
        let first = self.expression(&args[0], locals)?;
        let fields = match op {
            TimeOp::GetTime => self
                .cli_host
                .and_then(|host| host.clock_gettime(first.integer() as i32)),
            TimeOp::NanoSleep => {
                let nanos = self.expression(&args[1], locals)?.integer() as i64;
                self.cli_host
                    .and_then(|host| host.clock_nanosleep(first.integer() as i64, nanos))
            }
            TimeOp::RequireReading | TimeOp::RequireRange => {
                if first.boolean() {
                    return Ok(Value::Unit);
                }
                let kind = match op {
                    TimeOp::RequireReading => FailureKind::ClockRead,
                    _ => FailureKind::ClockRange,
                };
                return Err(RuntimeError::Failure { kind, span }.into());
            }
        }
        .ok_or_else(|| match op {
            TimeOp::NanoSleep => RuntimeError::CText {
                message: "operation requires the hosted standard library".into(),
                span,
            },
            _ => RuntimeError::ClockUnavailable(span),
        })?;
        Ok(i64_array(fields))
    }
}
