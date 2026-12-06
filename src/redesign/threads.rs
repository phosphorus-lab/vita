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
        let [worker, inputs @ ..] = arguments else {
            return Err(Diagnostic::new(
                span,
                "thread::parallel expects a named worker and at least one i64 input",
            ));
        };
        if inputs.is_empty() {
            return Err(Diagnostic::new(
                span,
                "thread::parallel requires at least one i64 input",
            ));
        }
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
        let mut args = Vec::with_capacity(inputs.len());
        let mut result_length = Some(inputs.len());
        for argument in inputs {
            if unshare(argument).1 {
                return Err(Diagnostic::new(
                    self.span(argument),
                    "ordinary shared references cannot cross threads; pass a sync handle",
                ));
            }
            let value = if inputs.len() == 1 {
                let array = array_type(Type::Cell(I64), None, span)?;
                let value = self.expr(argument, Some(&array))?;
                if !expression_terminates(&value) {
                    let Type::CellArray(elem, length) = &value.ty else {
                        return Err(Diagnostic::new(
                            span,
                            "a single argument to thread::parallel must be an i64 array",
                        ));
                    };
                    require_type(Some(&Type::Cell(I64)), elem, span)?;
                    result_length = *length;
                }
                value
            } else {
                self.scalar(argument, Some(I64))?
            };
            if expression_terminates(&value) {
                // Preserve earlier input evaluation on a non-local exit.
                let mut block = empty_block();
                block
                    .statements
                    .extend(args.into_iter().map(Statement::Evaluate));
                return Ok(block_value(block, value, span));
            }
            if inputs.len() != 1 {
                require_type(Some(&Type::Scalar(I64)), &value.ty, self.span(argument))?;
            }
            args.push(value);
        }
        let ty = array_type(Type::Cell(I64), result_length, span)?;
        let result = Type::Scalar(I64);
        let mapped_worker = self.compiler.names.get(name).copied().filter(|&declaration| {
            self.compiler.return_probe.is_none()
                && matches!(
                    self.compiler.functions[declaration].params.as_slice(),
                    [param] if param.variadic.as_ref().is_some_and(|pack| pack.mapping.is_some())
                )
        });
        let function = if let Some(declaration) = mapped_worker {
            self.mapped_worker(name, declaration, worker.span, span)?
        } else {
            let probe = Expr {
                kind: ExprKind::Literal(Literal::Integer("0i64".into())),
                span: worker.span,
            };
            let call = self.invoke(name, None, &[probe], Some(&result), span)?;
            require_type(Some(&result), &source_type(&call.ty), span)?;
            if self.compiler.return_probe.is_some() {
                return Ok(expression(ty, IrExpr::Unit, span));
            }
            let IrExpr::Call { function, .. } = call.kind else {
                unreachable!("checked ordinary thread worker call");
            };
            function
        };
        self.compiler.workers.push((function, span));
        Ok(expression(ty, IrExpr::Parallel { function, args }, span))
    }

    fn mapped_worker(
        &mut self,
        worker: &str,
        declaration: usize,
        worker_span: ast::Span,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let name = format!("{worker}#parallel");
        let caller = *self.compiler.active_calls.last().unwrap();
        let function = if let Some(index) = self.compiler.instances.iter().position(|instance| {
            instance.synthetic && instance.body.as_ref().is_some_and(|body| body.name == name)
        }) {
            index
        } else {
            let result = Type::Scalar(I64);
            let source = Expr {
                kind: ExprKind::Name(vec!["#worker input".into()]),
                span: ast::Span {
                    start: worker_span.start,
                    end: worker_span.start,
                },
            };
            let first_edge = self.compiler.instances[caller].callees.len();
            let mut adapter = Checker::new(
                self.compiler,
                self.declaration,
                Some(result.clone()),
                false,
                HashMap::new(),
            );
            let parameter = adapter.declare("#worker input", Type::Cell(I64), span)?;
            let value = adapter.invoke(worker, None, &[source], Some(&result), span)?;
            require_type(Some(&result), &source_type(&value.ty), span)?;
            let locals = adapter.locals;
            // Ordinary invocation checks and instantiates the worker and its mappers.
            // These call edges execute in the adapter, so the worker effect check
            // starts there and follows them just as for an ordinary worker.
            let callees = self.compiler.instances[caller]
                .callees
                .split_off(first_edge);
            let call_depth = callees
                .iter()
                .map(|&(callee, _)| self.compiler.instances[callee].call_depth + 1)
                .max()
                .unwrap_or(1);
            if self.compiler.instances.len() >= 256 {
                return Err(Diagnostic::new(span, "function instance limit exceeded"));
            }
            let id = self.compiler.instances.len();
            let result = return_abi(result, false);
            self.compiler.instances.push(Instance {
                synthetic: true,
                mapper_ordinal: None,
                mappers: Vec::new(),
                pending_mappers: Vec::new(),
                worker_effect: None,
                call_depth,
                callees,
                declaration,
                parameters: vec![Type::Scalar(I64)],
                generics: HashMap::new(),
                result: Some(result.clone()),
                call_context: None,
                body: Some(ir::Function {
                    name,
                    parameters: vec![parameter],
                    receiver: false,
                    result,
                    locals,
                    body: ir::Block {
                        statements: vec![Statement::Return(value)],
                        locals: Vec::new(),
                        returns: true,
                    },
                }),
            });
            id
        };
        self.compiler.record_call(function, span)?;
        self.compiler.instances[caller]
            .callees
            .push((function, span));
        Ok(function)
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
