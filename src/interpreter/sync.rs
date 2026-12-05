use super::*;

impl Interpreter<'_, '_> {
    pub(super) fn sync(
        &mut self,
        args: &[Expression],
        locals: &mut [Option<Value>],
        span: Span,
    ) -> Result<Value, EvalExit> {
        let mut values = [0; 8];
        for (slot, arg) in values.iter_mut().zip(args) {
            *slot = self.expression(arg, locals)?.integer() as i64;
        }
        let fields = self
            .cli_host
            .and_then(|host| host.sync_dispatch(values))
            .ok_or_else(|| RuntimeError::CText {
                message: "operation requires the hosted standard library".into(),
                span,
            })?;
        Ok(i64_array(fields))
    }
}
