//! Milestone 6: rule `loop-successor/v1`.
//!
//! Inside `for index in start..end { ... }` with an immutable `usize` index, the
//! expression `index + 1` cannot overflow: `index < end <= usize::MAX`. The checked
//! addition is replaced by `IncrementProven(index)`.

use crate::ir::{
    Binary, Block, Expression, ExpressionKind, Function, Program, Scalar, Statement, Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub function: usize,
    /// Ordinal of the `CheckedBinary` node in the fixed visit order.
    pub site: usize,
    pub index: usize,
}

impl std::fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "loop-successor/v1 function={} site={} index=local{}",
            self.function, self.site, self.index
        )
    }
}

type Visitor<'a> = dyn FnMut(&Expression, &[usize]) + 'a;

fn visit_block(block: &Block, loops: &mut Vec<usize>, visit: &mut Visitor) {
    for statement in &block.statements {
        visit_statement(statement, loops, visit);
    }
}

fn visit_statement(statement: &Statement, loops: &mut Vec<usize>, visit: &mut Visitor) {
    match statement {
        Statement::Initialize { value, .. }
        | Statement::Assign { value, .. }
        | Statement::CellUpdate { value, .. }
        | Statement::SetField { value, .. }
        | Statement::Return(value)
        | Statement::Evaluate(value)
        | Statement::Print { value, .. } => visit_expression(value, loops, visit),
        Statement::CellPathUpdate { path, value, .. }
        | Statement::CellPathRebind { path, value, .. } => {
            for projection in path {
                if let crate::ir::CellProjection::Index(index) = projection {
                    visit_expression(index, loops, visit);
                }
            }
            visit_expression(value, loops, visit);
        }
        Statement::CellArrayUpdate { index, value, .. } => {
            visit_expression(index, loops, visit);
            visit_expression(value, loops, visit);
        }
        Statement::Store {
            slice,
            index,
            value,
            ..
        } => {
            visit_expression(slice, loops, visit);
            visit_expression(index, loops, visit);
            visit_expression(value, loops, visit);
        }
        Statement::If {
            condition,
            then_block,
            else_block,
        } => {
            visit_expression(condition, loops, visit);
            visit_block(then_block, loops, visit);
            visit_block(else_block, loops, visit);
        }
        Statement::For {
            index,
            start,
            end,
            body,
            ..
        } => {
            visit_expression(start, loops, visit);
            visit_expression(end, loops, visit);
            loops.push(*index);
            visit_block(body, loops, visit);
            loops.pop();
        }
        Statement::While {
            condition, body, ..
        } => {
            visit_expression(condition, loops, visit);
            visit_block(body, loops, visit);
        }
        Statement::Loop { body, .. } | Statement::Block(body) => visit_block(body, loops, visit),
        Statement::Match { value, arms } => {
            visit_expression(value, loops, visit);
            for arm in arms {
                visit_block(&arm.body, loops, visit);
            }
        }
        Statement::Break | Statement::Continue | Statement::Drop(_) | Statement::ReleaseCell(_) => {
        }
    }
}

fn children(expression: &Expression) -> Vec<&Expression> {
    match &expression.kind {
        ExpressionKind::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            let mut children = match receiver {
                crate::ir::CellReceiver::Value(value) => vec![&**value],
                crate::ir::CellReceiver::Place { path, .. } => path
                    .iter()
                    .filter_map(|projection| match projection {
                        crate::ir::CellProjection::Index(index) => Some(&**index),
                        crate::ir::CellProjection::Field(_) => None,
                    })
                    .collect(),
            };
            children.extend(arguments);
            if let crate::ir::ReceiverCallee::Staged { body, .. } = callee {
                children.push(body);
            }
            children
        }

        ExpressionKind::Parallel { args: values, .. }
        | ExpressionKind::Primitive { args: values, .. }
        | ExpressionKind::Storage { args: values, .. }
        | ExpressionKind::CellRecordNew(values)
        | ExpressionKind::CellArrayNew(values)
        | ExpressionKind::Array(values)
        | ExpressionKind::Construct(values)
        | ExpressionKind::Variant { values, .. }
        | ExpressionKind::Call {
            arguments: values, ..
        } => values.iter().collect(),
        ExpressionKind::ReleaseCells { value, .. }
        | ExpressionKind::CellRecordField {
            receiver: value, ..
        }
        | ExpressionKind::UnwrapResult(value)
        | ExpressionKind::CellArrayLength(value)
        | ExpressionKind::CellNew(value)
        | ExpressionKind::CellRead(value)
        | ExpressionKind::CTextCall { value, .. }
        | ExpressionKind::CellAccess { cell: value, .. }
        | ExpressionKind::CellGrant(value)
        | ExpressionKind::Length(value)
        | ExpressionKind::Field { base: value, .. }
        | ExpressionKind::Try(value, _)
        | ExpressionKind::CheckedNegate(value)
        | ExpressionKind::Not(value) => vec![value],
        ExpressionKind::CheckArrayLength {
            array,
            length: index,
            ..
        }
        | ExpressionKind::CellArrayIndex { array, index } => vec![array, index],
        ExpressionKind::CellArraySlice {
            array, start, end, ..
        } => vec![array, start, end],
        ExpressionKind::IndexChecked { slice, index }
        | ExpressionKind::IndexProven { slice, index } => vec![slice, index],
        ExpressionKind::CheckedBinary { left, right, .. }
        | ExpressionKind::BinaryProven { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Logical { left, right, .. } => vec![left, right],
        _ => Vec::new(),
    }
}

fn visit_expression(expression: &Expression, loops: &mut Vec<usize>, visit: &mut Visitor) {
    if let ExpressionKind::IfValue {
        condition,
        then_block,
        then_value,
        else_block,
        else_value,
    } = &expression.kind
    {
        visit_expression(condition, loops, visit);
        visit_block(then_block, loops, visit);
        visit_expression(then_value, loops, visit);
        visit_block(else_block, loops, visit);
        visit_expression(else_value, loops, visit);
    }
    if let ExpressionKind::BlockValue { block, value } = &expression.kind {
        visit_block(block, loops, visit);
        visit_expression(value, loops, visit);
    }
    for child in children(expression) {
        visit_expression(child, loops, visit);
    }
    if matches!(expression.kind, ExpressionKind::CheckedBinary { .. }) {
        visit(expression, loops);
    }
}

/// `Some(index)` when the site is exactly `Local(index) + 1` at type `usize`.
fn successor_of(expression: &Expression) -> Option<usize> {
    let ExpressionKind::CheckedBinary {
        operation: Binary::Add,
        left,
        right,
    } = &expression.kind
    else {
        return None;
    };
    let usize_type = Type::Scalar(Scalar::Usize);
    if expression.ty != usize_type || left.ty != usize_type {
        return None;
    }
    let (ExpressionKind::Local(index), ExpressionKind::Integer(1)) = (&left.kind, &right.kind)
    else {
        return None;
    };
    Some(*index)
}

pub fn propose(function_number: usize, function: &Function) -> Vec<Certificate> {
    let mut output = Vec::new();
    let mut site = 0;
    visit_block(&function.body, &mut Vec::new(), &mut |expression, loops| {
        if let Some(index) = successor_of(expression)
            && loops.contains(&index)
        {
            output.push(Certificate {
                function: function_number,
                site,
                index,
            });
        }
        site += 1;
    });
    output
}

/// Replays a certificate against the function, rebuilding every fact from the IR.
pub fn verify(function: &Function, certificate: &Certificate) -> bool {
    let index_ok = function
        .locals
        .get(certificate.index)
        .is_some_and(|local| !local.mutable && local.ty == Type::Scalar(Scalar::Usize));
    if !index_ok {
        return false;
    }
    let mut site = 0;
    let mut valid = false;
    visit_block(&function.body, &mut Vec::new(), &mut |expression, loops| {
        if site == certificate.site {
            valid = successor_of(expression) == Some(certificate.index)
                && loops.contains(&certificate.index);
        }
        site += 1;
    });
    valid
}

/// Verifies and applies every proposed certificate.
pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    let mut accepted = Vec::new();
    let mut optimized = program.clone();
    for (number, function) in program.functions.iter().enumerate() {
        let certificates: Vec<_> = propose(number, function)
            .into_iter()
            .filter(|certificate| verify(function, certificate))
            .collect();
        apply(&mut optimized.functions[number], &certificates);
        accepted.extend(certificates);
    }
    (optimized, accepted)
}

/// Rewrites the certified sites. Callers must verify certificates first.
pub fn apply(function: &mut Function, certificates: &[Certificate]) {
    let mut site = 0;
    rewrite_block(&mut function.body, certificates, &mut site);
}

fn rewrite_block(block: &mut Block, certificates: &[Certificate], site: &mut usize) {
    for statement in &mut block.statements {
        match statement {
            Statement::Initialize { value, .. }
            | Statement::Assign { value, .. }
            | Statement::CellUpdate { value, .. }
            | Statement::SetField { value, .. }
            | Statement::Return(value)
            | Statement::Evaluate(value)
            | Statement::Print { value, .. } => rewrite_expression(value, certificates, site),
            Statement::CellPathUpdate { path, value, .. }
            | Statement::CellPathRebind { path, value, .. } => {
                for projection in path {
                    if let crate::ir::CellProjection::Index(index) = projection {
                        rewrite_expression(index, certificates, site);
                    }
                }
                rewrite_expression(value, certificates, site);
            }
            Statement::CellArrayUpdate { index, value, .. } => {
                rewrite_expression(index, certificates, site);
                rewrite_expression(value, certificates, site);
            }
            Statement::Store {
                slice,
                index,
                value,
                ..
            } => {
                rewrite_expression(slice, certificates, site);
                rewrite_expression(index, certificates, site);
                rewrite_expression(value, certificates, site);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                rewrite_expression(condition, certificates, site);
                rewrite_block(then_block, certificates, site);
                rewrite_block(else_block, certificates, site);
            }
            Statement::For {
                start, end, body, ..
            } => {
                rewrite_expression(start, certificates, site);
                rewrite_expression(end, certificates, site);
                rewrite_block(body, certificates, site);
            }
            Statement::While {
                condition, body, ..
            } => {
                rewrite_expression(condition, certificates, site);
                rewrite_block(body, certificates, site);
            }
            Statement::Loop { body, .. } | Statement::Block(body) => {
                rewrite_block(body, certificates, site)
            }
            Statement::Match { value, arms } => {
                rewrite_expression(value, certificates, site);
                for arm in arms {
                    rewrite_block(&mut arm.body, certificates, site);
                }
            }
            Statement::Break
            | Statement::Continue
            | Statement::Drop(_)
            | Statement::ReleaseCell(_) => {}
        }
    }
}

fn rewrite_expression(expression: &mut Expression, certificates: &[Certificate], site: &mut usize) {
    match &mut expression.kind {
        ExpressionKind::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            match receiver {
                crate::ir::CellReceiver::Value(value) => {
                    rewrite_expression(value, certificates, site)
                }
                crate::ir::CellReceiver::Place { path, .. } => {
                    for projection in path {
                        if let crate::ir::CellProjection::Index(index) = projection {
                            rewrite_expression(index, certificates, site);
                        }
                    }
                }
            }
            for argument in arguments {
                rewrite_expression(argument, certificates, site);
            }
            if let crate::ir::ReceiverCallee::Staged { body, .. } = callee {
                rewrite_expression(body, certificates, site);
            }
        }

        ExpressionKind::BlockValue { block, value } => {
            rewrite_block(block, certificates, site);
            rewrite_expression(value, certificates, site);
        }
        ExpressionKind::IfValue {
            condition,
            then_block,
            then_value,
            else_block,
            else_value,
        } => {
            rewrite_expression(condition, certificates, site);
            rewrite_block(then_block, certificates, site);
            rewrite_expression(then_value, certificates, site);
            rewrite_block(else_block, certificates, site);
            rewrite_expression(else_value, certificates, site);
        }
        ExpressionKind::Parallel { args: values, .. }
        | ExpressionKind::Primitive { args: values, .. }
        | ExpressionKind::Storage { args: values, .. }
        | ExpressionKind::CellRecordNew(values)
        | ExpressionKind::CellArrayNew(values)
        | ExpressionKind::Array(values)
        | ExpressionKind::Construct(values)
        | ExpressionKind::Variant { values, .. }
        | ExpressionKind::Call {
            arguments: values, ..
        } => values
            .iter_mut()
            .for_each(|value| rewrite_expression(value, certificates, site)),
        ExpressionKind::ReleaseCells { value, .. }
        | ExpressionKind::CellRecordField {
            receiver: value, ..
        }
        | ExpressionKind::UnwrapResult(value)
        | ExpressionKind::CellArrayLength(value)
        | ExpressionKind::CellNew(value)
        | ExpressionKind::CellRead(value)
        | ExpressionKind::CTextCall { value, .. }
        | ExpressionKind::CellAccess { cell: value, .. }
        | ExpressionKind::CellGrant(value)
        | ExpressionKind::Length(value)
        | ExpressionKind::Field { base: value, .. }
        | ExpressionKind::Try(value, _)
        | ExpressionKind::CheckedNegate(value)
        | ExpressionKind::Not(value) => rewrite_expression(value, certificates, site),
        ExpressionKind::CheckArrayLength {
            array,
            length: index,
            ..
        }
        | ExpressionKind::CellArrayIndex { array, index } => {
            rewrite_expression(array, certificates, site);
            rewrite_expression(index, certificates, site);
        }
        ExpressionKind::CellArraySlice {
            array, start, end, ..
        } => {
            rewrite_expression(array, certificates, site);
            rewrite_expression(start, certificates, site);
            rewrite_expression(end, certificates, site);
        }
        ExpressionKind::IndexChecked { slice, index }
        | ExpressionKind::IndexProven { slice, index } => {
            rewrite_expression(slice, certificates, site);
            rewrite_expression(index, certificates, site);
        }
        ExpressionKind::CheckedBinary { left, right, .. }
        | ExpressionKind::BinaryProven { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Logical { left, right, .. } => {
            rewrite_expression(left, certificates, site);
            rewrite_expression(right, certificates, site);
        }
        _ => {}
    }
    if matches!(expression.kind, ExpressionKind::CheckedBinary { .. }) {
        let current = *site;
        *site += 1;
        if let Some(certificate) = certificates
            .iter()
            .find(|certificate| certificate.site == current)
        {
            expression.kind = ExpressionKind::IncrementProven(certificate.index);
        }
    }
}
