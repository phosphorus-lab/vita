use super::Target;
use crate::ir::{
    Block, CellReceiver, Expression, ExpressionKind as Expr, Function, Local, ReceiverCallee,
    Statement, Type,
};
use crate::specialize::map_block;

/// Preserve the managed entry for calls whose cell identity or shared-write
/// access cannot be represented by the scalar ABI.
pub(super) fn rewrite(
    function: &mut Function,
    targets: &[Option<Target>],
    fresh_results: &[bool],
) -> usize {
    let mut rewritten = 0;
    map_block(&mut function.body, &mut |expression| {
        let (arguments, result, rebox, target) = match &expression.kind {
            Expr::CellRead(cell) => {
                if let Expr::CellNew(value) = &cell.kind
                    && scalar_call_target(value).is_some_and(|variant| {
                        targets
                            .iter()
                            .flatten()
                            .any(|target| target.variant == variant)
                    })
                {
                    // This raw call was already counted when its fresh result
                    // was boxed. A direct read can consume the value as is.
                    *expression = (**value).clone();
                    return;
                }
                let Some((function, arguments, erased_receiver)) = operands(&cell.kind) else {
                    return;
                };
                let Some(target) = targets.get(function).and_then(Option::as_ref) else {
                    return;
                };
                // Preserved result edges are handled while visiting the call
                // child. A managed fallback must still return its cell.
                if !target.scalar_result || target.erased_receiver != erased_receiver {
                    return;
                }
                (arguments, expression.ty.clone(), false, target)
            }
            kind => {
                let Some((function, arguments, erased_receiver)) = operands(kind) else {
                    return;
                };
                let Some(target) = targets.get(function).and_then(Option::as_ref) else {
                    return;
                };
                if target.erased_receiver != erased_receiver {
                    return;
                }
                if !target.scalar_result {
                    (arguments, expression.ty.clone(), false, target)
                } else if fresh_results.get(function).copied() == Some(true)
                    && let Type::Cell(scalar) = expression.ty
                {
                    (arguments, Type::Scalar(scalar), true, target)
                } else {
                    return;
                }
            }
        };

        let Some(arguments) = prepare_arguments(arguments, &target.scalar_parameters) else {
            return;
        };
        let value = value_call(
            result,
            expression.span,
            target.variant,
            arguments,
            &mut function.locals,
        );
        if rebox {
            expression.kind = Expr::CellNew(Box::new(value));
        } else {
            *expression = value;
        }
        rewritten += 1;
    });
    rewritten
}

/// A direct unshared local receiver requires no evaluation or projection.
fn operands(kind: &Expr) -> Option<(usize, &[Expression], bool)> {
    match kind {
        Expr::Call {
            function,
            arguments,
        } => Some((*function, arguments, false)),
        Expr::CellMethodCall {
            callee: ReceiverCallee::Function(function),
            receiver: CellReceiver::Place { path, .. },
            arguments,
            shared: false,
        } if path.is_empty() => Some((*function, arguments, true)),
        _ => None,
    }
}

fn scalar_call_target(value: &Expression) -> Option<usize> {
    match &value.kind {
        Expr::Call { function, .. } => Some(*function),
        Expr::BlockValue { value, .. } => scalar_call_target(value),
        _ => None,
    }
}

fn ordinary_scalar_argument(argument: &Expression) -> bool {
    if !matches!(argument.ty, Type::Cell(scalar) if !scalar.managed_bytes()) {
        return false;
    }
    match &argument.kind {
        Expr::CellNew(_) | Expr::CellAccess { shared: false, .. } => true,
        Expr::ReleaseCells { value, .. } => ordinary_scalar_argument(value),
        _ => false,
    }
}

/// A fresh cell has no aliases that can change its scalar value while a later
/// argument evaluates. Preserve any releases that took place after creating it.
fn fresh_scalar(argument: &Expression) -> Option<Expression> {
    match &argument.kind {
        Expr::CellNew(value) => Some((**value).clone()),
        Expr::CellAccess {
            shared: false,
            cell,
        } => fresh_scalar(cell),
        Expr::BlockValue { block, value } if !block.returns => {
            let value = fresh_scalar(value)?;
            Some(Expression {
                ty: value.ty.clone(),
                kind: Expr::BlockValue {
                    block: block.clone(),
                    value: Box::new(value),
                },
                span: argument.span,
            })
        }
        Expr::IfValue {
            condition,
            then_block,
            then_value,
            else_block,
            else_value,
        } => {
            let then_value = fresh_scalar(then_value)?;
            let else_value = fresh_scalar(else_value)?;
            Some(Expression {
                ty: then_value.ty.clone(),
                kind: Expr::IfValue {
                    condition: condition.clone(),
                    then_block: then_block.clone(),
                    then_value: Box::new(then_value),
                    else_block: else_block.clone(),
                    else_value: Box::new(else_value),
                },
                span: argument.span,
            })
        }
        Expr::ReleaseCells { value, locals } => {
            let value = fresh_scalar(value)?;
            Some(Expression {
                ty: value.ty.clone(),
                kind: Expr::ReleaseCells {
                    value: Box::new(value),
                    locals: locals.clone(),
                },
                span: argument.span,
            })
        }
        _ => None,
    }
}

fn read_cell(mut value: Expression) -> Expression {
    // A scalar read observes the value, so it does not need the call grant.
    while let Expr::CellAccess {
        cell,
        shared: false,
    } = value.kind
    {
        value = *cell;
    }
    let Type::Cell(scalar) = value.ty else {
        unreachable!("checked scalar cell argument");
    };
    Expression {
        ty: Type::Scalar(scalar),
        span: value.span,
        kind: Expr::CellRead(Box::new(value)),
    }
}

struct Argument {
    value: Expression,
    read: bool,
}

impl Argument {
    fn into_value(self) -> Expression {
        if self.read {
            read_cell(self.value)
        } else {
            self.value
        }
    }
}

/// Numeric arrays contain typed element cells. A floating-point array cannot
/// supply an integer cell (and vice versa), including through slices or rows.
/// Leave records, enums, and same-family numeric arguments conservative.
fn disjoint_numeric_array(argument: &Type, array: &Type) -> bool {
    let Type::Cell(scalar) = argument else {
        return false;
    };
    let Type::CellArray(first, _) = array else {
        return false;
    };
    let mut element = first.as_ref();
    while let Type::CellArray(inner, _) = element {
        element = inner;
    }
    matches!(element, Type::Cell(item) if
        scalar.integer() && item.floating() || scalar.floating() && item.integer())
}

fn prepare_arguments(
    arguments: &[Expression],
    scalar_parameters: &[bool],
) -> Option<Vec<Argument>> {
    if arguments.len() != scalar_parameters.len() {
        return None;
    }
    let retained: Vec<_> = arguments
        .iter()
        .zip(scalar_parameters)
        .filter_map(|(arg, &scalar)| (!scalar).then_some(&arg.ty))
        .collect();
    arguments
        .iter()
        .zip(scalar_parameters)
        .map(|(argument, &scalar)| {
            if !scalar {
                return Some(Argument {
                    value: argument.clone(),
                    read: false,
                });
            }
            if !ordinary_scalar_argument(argument) {
                return None;
            }
            if let Some(value) = fresh_scalar(argument) {
                return Some(Argument { value, read: false });
            }
            // A retained argument that could reach this cell may mutate it in
            // the callee, after an eager scalar read would have taken place.
            retained
                .iter()
                .all(|ty| disjoint_numeric_array(&argument.ty, ty))
                .then(|| Argument {
                    value: argument.clone(),
                    read: true,
                })
        })
        .collect()
}

fn value_call(
    ty: Type,
    span: crate::diagnostic::Span,
    clone: usize,
    arguments: Vec<Argument>,
    locals: &mut Vec<Local>,
) -> Expression {
    let may_read_too_early = arguments
        .iter()
        .take(arguments.len().saturating_sub(1))
        .any(|argument| argument.read);
    let call = |arguments| Expression {
        ty: ty.clone(),
        span,
        kind: Expr::Call {
            function: clone,
            arguments,
        },
    };
    if !may_read_too_early {
        return call(arguments.into_iter().map(Argument::into_value).collect());
    }

    // The managed call evaluates all argument expressions before the callee
    // reads any parameter. Holding the selected cells through later argument
    // evaluation preserves both shared writes and copy-on-write detachment.
    let mut block = Block {
        statements: Vec::with_capacity(arguments.len()),
        locals: Vec::with_capacity(arguments.len()),
        returns: false,
    };
    let mut staged = Vec::with_capacity(arguments.len());
    for Argument { value, read } in arguments {
        let local = locals.len();
        let slot = Expression {
            ty: value.ty.clone(),
            span: value.span,
            kind: Expr::Local(local),
        };
        locals.push(Local {
            name: "#scalar call argument".into(),
            ty: value.ty.clone(),
            mutable: false,
            drop: None,
        });
        block.locals.push(local);
        block
            .statements
            .push(Statement::Initialize { local, value });
        staged.push(Argument { value: slot, read }.into_value());
    }
    Expression {
        ty: ty.clone(),
        span,
        kind: Expr::BlockValue {
            block,
            value: Box::new(call(staged)),
        },
    }
}
