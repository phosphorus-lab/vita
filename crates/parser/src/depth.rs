use crate::{ParseError, ast::*};

pub(super) const MAX_NESTING: usize = 64;

#[derive(Clone, Copy)]
enum Node<'a> {
    Block(&'a Block),
    Statement(&'a Stmt),
    Expression(&'a Expr),
    Type(&'a Type),
}

pub(super) fn validate(program: &Program) -> Result<(), ParseError> {
    let mut pending = vec![(Node::Block(&program.body), 1)];
    for item in &program.items {
        match item {
            Item::Function(function) => function_roots(function, &mut pending),
            Item::Impl {
                target, methods, ..
            } => {
                pending.push((Node::Type(target), 1));
                for method in methods {
                    function_roots(method, &mut pending);
                }
            }
            Item::Class { methods, .. } => {
                for method in methods {
                    function_roots(method, &mut pending);
                }
            }
            Item::Struct { fields, .. } => {
                pending.extend(
                    fields
                        .iter()
                        .filter_map(|field| field.ty.as_ref())
                        .map(|ty| (Node::Type(ty), 1)),
                );
            }
            Item::Enum { variants, .. } => {
                pending.extend(
                    variants
                        .iter()
                        .flat_map(|variant| &variant.payloads)
                        .map(|ty| (Node::Type(ty), 1)),
                );
            }
            Item::Import { .. } => {}
        }
    }
    while let Some((node, level)) = pending.pop() {
        if level > MAX_NESTING {
            let span = match node {
                Node::Expression(expression) => expression.span,
                _ => Span { start: 0, end: 0 },
            };
            return Err(ParseError::new(
                span,
                "syntax nesting exceeds the compiler limit",
            ));
        }
        let mut push = |child| pending.push((child, level + 1));
        match node {
            Node::Block(block) => {
                block
                    .statements
                    .iter()
                    .for_each(|stmt| push(Node::Statement(stmt)));
                if let Some(tail) = &block.tail {
                    push(Node::Expression(tail));
                }
            }
            Node::Type(Type::Named { args, .. }) => args.iter().for_each(|ty| push(Node::Type(ty))),
            Node::Type(Type::Array { element, .. }) => push(Node::Type(element)),
            Node::Type(Type::Unit) => {}
            Node::Statement(statement) => match statement {
                Stmt::Bind { ty, value, .. } => {
                    if let Some(ty) = ty {
                        push(Node::Type(ty));
                    }
                    push(Node::Expression(value));
                }
                Stmt::Assign { target, value, .. } => {
                    push(Node::Expression(target));
                    push(Node::Expression(value));
                }
                Stmt::Expr(value) | Stmt::Return(Some(value)) => push(Node::Expression(value)),
                Stmt::If { branches, fallback } => {
                    for (condition, block) in branches {
                        push(Node::Expression(condition));
                        push(Node::Block(block));
                    }
                    if let Some(fallback) = fallback {
                        push(Node::Block(fallback));
                    }
                }
                Stmt::Loop { header, body } => {
                    match header {
                        LoopHeader::While(value) => push(Node::Expression(value)),
                        LoopHeader::Each {
                            iterable,
                            range_end,
                            ..
                        } => {
                            if let Some((end, _)) = range_end {
                                push(Node::Expression(end));
                            }
                            push(Node::Expression(iterable));
                        }
                        LoopHeader::Always => {}
                    }
                    push(Node::Block(body));
                }
                Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
            },
            Node::Expression(expression) => match &expression.kind {
                ExprKind::Array(elements) => elements
                    .iter()
                    .for_each(|element| push(Node::Expression(element))),
                ExprKind::ArrayRepeat { value, count } => {
                    push(Node::Expression(value));
                    push(Node::Expression(count));
                }
                ExprKind::Block(block) => push(Node::Block(block)),
                ExprKind::Share(value) | ExprKind::Unary { value, .. } => {
                    push(Node::Expression(value))
                }
                ExprKind::Binary { left, right, .. } => {
                    push(Node::Expression(left));
                    push(Node::Expression(right));
                }
                ExprKind::Call { callee, args } => {
                    push(Node::Expression(callee));
                    args.iter()
                        .for_each(|argument| push(Node::Expression(argument)));
                }
                ExprKind::Field { receiver, .. } => {
                    if let Some(receiver) = receiver {
                        push(Node::Expression(receiver));
                    }
                }
                ExprKind::Index { base, index } => {
                    push(Node::Expression(base));
                    push(Node::Expression(index));
                }
                ExprKind::Slice {
                    base, start, end, ..
                } => {
                    push(Node::Expression(base));
                    push(Node::Expression(start));
                    push(Node::Expression(end));
                }
                ExprKind::If { condition, yes, no } => {
                    push(Node::Expression(condition));
                    push(Node::Block(yes));
                    push(Node::Block(no));
                }
                ExprKind::Match { subjects, cases } => {
                    for subject in subjects {
                        push(Node::Expression(subject));
                    }
                    cases
                        .iter()
                        .for_each(|case| push(Node::Expression(&case.body)));
                }
                ExprKind::Record { ty, fields } => {
                    if let Some(t) = ty {
                        push(Node::Type(t));
                    }
                    for (_, value) in fields {
                        push(Node::Expression(value));
                    }
                }
                ExprKind::Lambda { params, body } => {
                    params
                        .iter()
                        .filter_map(|param| param.ty.as_ref())
                        .for_each(|ty| push(Node::Type(ty)));
                    push(Node::Expression(body));
                }
                ExprKind::Literal(_) | ExprKind::Name(_) => {}
            },
        }
    }
    Ok(())
}

fn function_roots<'a>(function: &'a Function, pending: &mut Vec<(Node<'a>, usize)>) {
    for arm in function
        .params
        .iter()
        .filter_map(|p| p.variadic.as_ref()?.mapping.as_ref())
        .flatten()
    {
        pending.push((Node::Expression(&arm.body), 1));
        pending.extend(arm.patterns.iter().flatten().map(|ty| (Node::Type(ty), 1)));
    }

    pending.push((Node::Block(&function.body), 1));
    pending.extend(
        function
            .params
            .iter()
            .filter_map(|param| param.ty.as_ref())
            .map(|ty| (Node::Type(ty), 1)),
    );
    if let Some(result) = &function.return_type {
        pending.push((Node::Type(result), 1));
    }
}
