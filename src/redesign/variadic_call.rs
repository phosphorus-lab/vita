use super::*;

pub(super) struct MappedCall<'a> {
    pub target: Option<usize>,
    pub mappers: &'a [variadics::Mapper],
    pub result: Type,
}

pub(super) struct PartialCall<'a> {
    pub declaration: usize,
    pub parameters: &'a [Type],
    pub generics: &'a HashMap<String, Type>,
    pub total: usize,
    pub expected: Option<&'a Type>,
}

impl Checker<'_, '_> {
    pub(super) fn diverging_invocation(
        &mut self,
        call: PartialCall<'_>,
        mut receiver: Option<MethodReceiver>,
        mut arguments: Vec<Expression>,
        diverging: Expression,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Some((mappers, result)) = self.partial_mappers(
            call.declaration,
            call.parameters,
            call.generics,
            call.total,
            call.expected,
            span,
        )?
        else {
            return Ok(self.diverging_call(receiver, arguments, diverging, span));
        };
        if self.compiler.functions[call.declaration]
            .name
            .starts_with(records::SCALAR_METHOD)
        {
            let value = self.read_receiver(receiver.take().expect("scalar method receiver"), span);
            arguments.insert(0, cell(value, false));
        }
        arguments.push(diverging);
        Ok(self.mapped_call(
            receiver,
            arguments,
            MappedCall {
                target: None,
                mappers: &mappers,
                result,
            },
            span,
        ))
    }

    pub(super) fn mapped_call(
        &mut self,
        receiver: Option<MethodReceiver>,
        arguments: Vec<Expression>,
        call: MappedCall<'_>,
        span: Span,
    ) -> Expression {
        let first = call.mappers[0].ordinal;
        let bool_ty = Type::Scalar(Scalar::Bool);
        let boolean = |value| expression(bool_ty.clone(), IrExpr::Boolean(value), span);
        let call_result = (call.result != Type::Unit)
            .then(|| self.temporary(call.result.clone(), true, "#call result"));
        let finished = self.temporary(bool_ty.clone(), true, "#mapping returned");
        let mut block = empty_block();
        block
            .locals
            .extend(call_result.into_iter().chain([finished]));
        block.statements.push(Statement::Initialize {
            local: finished,
            value: boolean(false),
        });
        let receiver_binding = receiver
            .as_ref()
            .map(|receiver| self.temporary(receiver.ty.clone(), true, "#captured receiver"));
        let mut values: Vec<_> = receiver_binding
            .map(|local| self.local(local, span))
            .into_iter()
            .collect();
        // Each conversion is part of its raw argument's evaluation stage.
        // A returned result bypasses all later stages and the target body.
        let mut terminal_mapper = false;
        let mut may_have_returned = false;
        for (ordinal, argument) in (values.len()..).zip(arguments) {
            let mut stage = empty_block();
            if expression_terminates(&argument) {
                stage.statements.push(Statement::Evaluate(argument));
                stage.returns = true;
                self.append_mapped_stage(&mut block, stage, may_have_returned, finished, span);
                break;
            }
            let raw = self.temporary(argument.ty.clone(), false, "#call argument");
            block.locals.push(raw);
            stage.statements.push(Statement::Initialize {
                local: raw,
                value: argument,
            });
            let mapper = call
                .mappers
                .get(ordinal.saturating_sub(first))
                .filter(|mapper| mapper.ordinal == ordinal);
            if let Some(mapper) = mapper {
                let Type::CellEnum { variants, .. } = &mapper.outcome else {
                    unreachable!("checked mapper returns a tagged outcome");
                };
                let prefix = values[..first].iter().cloned();
                let kind = mapped_target(
                    mapper.function,
                    receiver_binding,
                    prefix.chain([self.local(raw, span)]),
                );
                let outcome = expression(mapper.outcome.clone(), kind, span);
                let mapped =
                    self.temporary(variants[0].1.clone().unwrap(), false, "#mapped argument");
                block.locals.push(mapped);
                let mut returned = self.mapper_arm(1, call_result, span);
                returned.body.statements.push(Statement::Assign {
                    local: finished,
                    value: boolean(true),
                });
                stage.statements.push(Statement::Match {
                    value: outcome,
                    arms: vec![self.mapper_arm(0, Some(mapped), span), returned],
                });
                values.push(self.local(mapped, span));
                terminal_mapper = mapper.terminates;
            } else {
                values.push(self.local(raw, span));
            }
            self.append_mapped_stage(&mut block, stage, may_have_returned, finished, span);
            if let Some(mapper) = mapper {
                may_have_returned |= mapper.may_return;
            }
            if terminal_mapper {
                break;
            }
        }

        if let Some(function) = call.target.filter(|_| !terminal_mapper) {
            let mut invoke = empty_block();
            let kind = mapped_target(function, receiver_binding, values);
            let value = expression(call.result.clone(), kind, span);
            invoke.statements.push(match call_result {
                Some(local) => Statement::Assign { local, value },
                None => Statement::Evaluate(value),
            });
            self.append_mapped_stage(&mut block, invoke, may_have_returned, finished, span);
        }
        let value = call_result.map_or_else(|| unit(span), |local| self.local(local, span));
        let body = block_value(block, value, span);
        if let (Some(receiver), Some(binding)) = (receiver, receiver_binding) {
            expression(
                call.result,
                IrExpr::CellMethodCall {
                    callee: ir::ReceiverCallee::Staged {
                        binding,
                        body: Box::new(body),
                    },
                    receiver: receiver.access,
                    arguments: Vec::new(),
                    shared: receiver.shared,
                },
                span,
            )
        } else {
            body
        }
    }

    fn mapper_arm(&mut self, variant: usize, destination: Option<usize>, span: Span) -> ir::Arm {
        // Match bindings belong to their arm. Assign the payload into the
        // outer slot so its lifetime continues through the remaining stages.
        let mut body = empty_block();
        let payload = destination.map(|destination| {
            let payload = self.temporary(
                self.locals[destination].ty.clone(),
                false,
                "#mapper payload",
            );
            body.locals.push(payload);
            body.statements.push(Statement::Assign {
                local: destination,
                value: self.local(payload, span),
            });
            payload
        });
        ir::Arm {
            variant: Some(variant),
            bindings: vec![payload],
            body,
        }
    }

    fn append_mapped_stage(
        &self,
        block: &mut ir::Block,
        stage: ir::Block,
        may_have_returned: bool,
        finished: usize,
        span: Span,
    ) {
        if may_have_returned {
            block.statements.push(Statement::If {
                condition: self.local(finished, span),
                then_block: empty_block(),
                else_block: stage,
            });
        } else {
            block.returns = stage.returns;
            block.statements.extend(stage.statements);
        }
    }
}

fn mapped_target(
    function: usize,
    receiver: Option<usize>,
    arguments: impl IntoIterator<Item = Expression>,
) -> IrExpr {
    if let Some(local) = receiver {
        IrExpr::CellMethodCall {
            callee: ir::ReceiverCallee::Function(function),
            receiver: ir::CellReceiver::Place {
                local,
                path: Vec::new(),
            },
            arguments: arguments.into_iter().skip(1).collect(),
            shared: false,
        }
    } else {
        IrExpr::Call {
            function,
            arguments: arguments.into_iter().collect(),
        }
    }
}
