use super::*;
use std::collections::HashSet;

const I64: Scalar = Scalar::Integer {
    bits: 64,
    signed: true,
};

impl Checker<'_, '_> {
    /// Record effects during regular lowering, including effects reached only
    /// through generic specializations or recursive and indirect method calls.
    pub(super) fn worker_effect(&mut self, effect: &str) {
        if self.compiler.return_probe.is_none() {
            let caller = *self.compiler.active_calls.last().unwrap();
            self.compiler.instances[caller]
                .worker_effect
                .get_or_insert_with(|| effect.to_owned());
        }
    }

    pub(super) fn parallel(
        &mut self,
        arguments: &[Expr],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let [worker, first, second] = arguments else {
            return Err(Diagnostic::new(
                span,
                "thread::parallel expects a named worker and two i64 inputs",
            ));
        };
        let ExprKind::Name(path) = &worker.kind else {
            return Err(Diagnostic::new(
                span,
                "thread workers must be named functions without captures",
            ));
        };
        let [name] = path.as_slice() else {
            return Err(Diagnostic::new(span, "expected a named thread worker"));
        };
        if self.scopes.iter().any(|scope| scope.contains_key(name)) {
            return Err(Diagnostic::new(
                span,
                "thread workers must be named functions without captures",
            ));
        }
        self.worker_effect("nested thread::parallel");
        let mut args = Vec::with_capacity(2);
        for argument in [first, second] {
            if unshare(argument).1 {
                return Err(Diagnostic::new(
                    self.span(argument),
                    "ordinary shared references cannot cross threads; pass a sync handle",
                ));
            }
            let value = self.scalar(argument, Some(I64))?;
            if expression_terminates(&value) {
                // Preserve earlier input evaluation on a non-local exit.
                let mut block = empty_block();
                block
                    .statements
                    .extend(args.into_iter().map(Statement::Evaluate));
                return Ok(block_value(block, value, span));
            }
            require_type(Some(&Type::Scalar(I64)), &value.ty, self.span(argument))?;
            args.push(value);
        }
        let probe = Expr {
            kind: ExprKind::Literal(Literal::Integer("0i64".into())),
            span: worker.span,
        };
        let call = self.invoke(name, None, &[probe], Some(&Type::Scalar(I64)), span)?;
        require_type(Some(&Type::Scalar(I64)), &source_type(&call.ty), span)?;
        let ty = array_type(Type::Cell(I64), Some(2), span)?;
        if self.compiler.return_probe.is_some() {
            return Ok(expression(ty, IrExpr::Unit, span));
        }
        let IrExpr::Call { function, .. } = call.kind else {
            unreachable!("named worker call")
        };
        self.compiler.workers.push((function, span));
        Ok(expression(ty, IrExpr::Parallel { function, args }, span))
    }
}

impl Compiler<'_> {
    pub(super) fn check_workers(&self) -> Result<(), Diagnostic> {
        for &(worker, span) in &self.workers {
            let mut pending = vec![worker];
            let mut seen = HashSet::new();
            while let Some(id) = pending.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let instance = &self.instances[id];
                if let Some(effect) = &instance.worker_effect {
                    let name = &self.functions[instance.declaration].name;
                    return Err(Diagnostic::new(
                        span,
                        format!(
                            "thread worker reaches unsupported operation `{effect}` in `{name}`"
                        ),
                    ));
                }
                pending.extend(instance.callees.iter().map(|(callee, _)| *callee));
            }
        }
        Ok(())
    }
}
