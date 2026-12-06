//! Keep fresh, nonescaping loop-carried scalar results out of managed cells.
use super::Target;
use crate::diagnostic::Span;
use crate::ir::{
    Block, Expression, ExpressionKind as Expr, Function, Local, Scalar, Statement, Type,
};

const FLAG: Type = Type::Scalar(Scalar::Bool);

pub(super) fn rewrite(function: &mut Function, targets: &[Option<Target>], fresh: &[bool]) {
    let Some(Statement::Return(result)) = function.body.statements.last() else {
        return;
    };
    let Some(accumulator) = unshared_local(result) else {
        return;
    };
    if !function.parameters.contains(&accumulator) {
        return;
    }
    let Type::Cell(scalar) = result.ty else {
        return;
    };
    let raw_type = Type::Scalar(scalar);
    let raw = function.locals.len();
    let initialized = raw + 1;
    let span = result.span;
    let result = result.clone();
    let end = function.body.statements.len() - 1;
    for (loop_index, statement) in function.body.statements[..end].iter().enumerate() {
        let Statement::While { body, .. } = statement else {
            continue;
        };
        for (step_index, statement) in body.statements.iter().enumerate() {
            let Statement::Assign {
                local: destination,
                value,
            } = statement
            else {
                continue;
            };
            if *destination != accumulator {
                continue;
            }
            let Some(first) = unboxed_result(value) else {
                continue;
            };
            if first.ty != raw_type {
                continue;
            }
            let Some((steady, removed_stage)) = next_step(first, accumulator, raw, targets, fresh)
            else {
                continue;
            };
            // Check the entire frame with the two known cell uses removed.
            // Reject any remaining read, escape, or update of the binding.
            let mut candidate = function.clone();
            candidate.locals.extend([
                local("#scalar recurrence value", raw_type.clone()),
                local("#scalar recurrence initialized", FLAG),
            ]);
            let Statement::While { body, .. } = &mut candidate.body.statements[loop_index] else {
                unreachable!();
            };
            body.statements[step_index] = Statement::Evaluate(steady.clone());
            candidate.body.statements[end] =
                Statement::Evaluate(expression(Type::Unit, span, Expr::Unit));
            if !crate::scalar_locals::unused_cell(&candidate, accumulator)
                || removed_stage
                    .is_some_and(|slot| !crate::scalar_locals::unused_cell(&candidate, slot))
            {
                continue;
            }

            let ready = expression(FLAG, span, Expr::Local(initialized));
            let Statement::While { body, .. } = &mut candidate.body.statements[loop_index] else {
                unreachable!();
            };
            body.statements[step_index] = Statement::Assign {
                local: raw,
                value: select(ready.clone(), steady, first.clone()),
            };
            body.statements.insert(
                step_index + 1,
                Statement::If {
                    condition: ready.clone(),
                    then_block: empty(),
                    else_block: Block {
                        statements: vec![
                            Statement::ReleaseCell(accumulator),
                            Statement::Assign {
                                local: initialized,
                                value: expression(FLAG, span, Expr::Boolean(true)),
                            },
                        ],
                        ..empty()
                    },
                },
            );
            candidate.body.statements[end] = Statement::Return(select(
                ready,
                expression(
                    result.ty.clone(),
                    span,
                    Expr::CellNew(Box::new(expression(
                        raw_type.clone(),
                        span,
                        Expr::Local(raw),
                    ))),
                ),
                result,
            ));
            candidate.body.statements.insert(
                0,
                Statement::Initialize {
                    local: initialized,
                    value: expression(FLAG, span, Expr::Boolean(false)),
                },
            );
            candidate.body.locals.extend([raw, initialized]);
            *function = candidate;
            return;
        }
    }
}

fn unshared_local(value: &Expression) -> Option<usize> {
    match &value.kind {
        Expr::Local(local) => Some(*local),
        Expr::CellAccess {
            cell,
            shared: false,
        } => unshared_local(cell),
        _ => None,
    }
}

fn unboxed_result(value: &Expression) -> Option<&Expression> {
    match &value.kind {
        Expr::CellNew(raw) => Some(raw),
        Expr::CellAccess {
            cell,
            shared: false,
        } => unboxed_result(cell),
        _ => None,
    }
}

/// A scalar ABI call has already separated argument evaluation from loading
/// cells. Keep that schedule for the first step. Later steps can replace the
/// staged accumulator pointer and its corresponding read with the raw local.
fn next_step(
    first: &Expression,
    accumulator: usize,
    raw: usize,
    targets: &[Option<Target>],
    fresh: &[bool],
) -> Option<(Expression, Option<usize>)> {
    let mut steady = first.clone();
    let (call, staged) = match &mut steady.kind {
        Expr::BlockValue { block, value } => (value.as_mut(), Some(block)),
        _ => (&mut steady, None),
    };
    let Expr::Call {
        function,
        arguments,
    } = &mut call.kind
    else {
        return None;
    };
    if !targets.iter().enumerate().any(|(source, target)| {
        fresh[source]
            && target
                .as_ref()
                .is_some_and(|target| target.variant == *function)
    }) {
        return None;
    }
    let (slot, stage_position) = if let Some(block) = staged.as_deref() {
        block
            .statements
            .iter()
            .enumerate()
            .find_map(|(position, statement)| {
                if let Statement::Initialize { local, value } = statement
                    && unshared_local(value) == Some(accumulator)
                {
                    return Some((*local, Some(position)));
                }
                None
            })?
    } else {
        (accumulator, None)
    };
    let argument = arguments.iter_mut().find(|argument| {
        matches!(&argument.kind, Expr::CellRead(cell) if unshared_local(cell) == Some(slot))
    })?;
    argument.kind = Expr::Local(raw);
    if let (Some(block), Some(position)) = (staged, stage_position) {
        block.statements.remove(position);
        block.locals.retain(|&local| local != slot);
    }
    Some((steady, stage_position.map(|_| slot)))
}

fn empty() -> Block {
    Block {
        statements: Vec::new(),
        locals: Vec::new(),
        returns: false,
    }
}

fn local(name: &str, ty: Type) -> Local {
    Local {
        name: name.into(),
        ty,
        mutable: true,
        drop: None,
    }
}

fn expression(ty: Type, span: Span, kind: Expr) -> Expression {
    Expression { ty, span, kind }
}

fn select(condition: Expression, then_value: Expression, else_value: Expression) -> Expression {
    expression(
        then_value.ty.clone(),
        then_value.span,
        Expr::IfValue {
            condition: Box::new(condition),
            then_block: empty(),
            then_value: Box::new(then_value),
            else_block: empty(),
            else_value: Box::new(else_value),
        },
    )
}
