//! Milestone 2: one replayable proof rule, canonical loop bounds-check elimination.
//!
//! Rule `loop-bounds/v1`: inside `for index in 0..S.len() { ... }`, a load `S[index]`
//! from the same storage root `S` cannot fail its bounds check, because
//! - the loop index is immutable and only takes values in `[0, captured length)`,
//! - slice bindings cannot be reassigned and array lengths are static,
//!   so the root's length equals the captured bound for the whole body.
//!
//! Candidates are proposed by `propose`; each certificate is then replayed by the
//! independent `verify` against the original Checked IR. Only verified sites are
//! rewritten, and only the bounds-failure branch is removed: the load, overflow
//! checks, effects and control flow are preserved.

use crate::ir::{Block, Expression, ExpressionKind, Function, Program, Statement, Type};
use std::fmt;

pub const RULE: &str = "loop-bounds/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub function: usize,
    pub site: usize,
    pub index: usize,
    pub root: usize,
}

impl fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(
            formatter,
            "{RULE} function={} site={} index=local{} root=local{}",
            self.function, self.site, self.index, self.root
        )
    }
}

/// Returns the optimized program and the certificates that justified each rewrite.
pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    let mut accepted = Vec::new();
    let mut optimized = program.clone();
    for (number, function) in program.functions.iter().enumerate() {
        let certificates: Vec<_> = propose(number, function)
            .into_iter()
            .filter(|certificate| verify(function, certificate))
            .collect();
        let mut site = 0;
        rewrite_block(
            &mut optimized.functions[number].body,
            &certificates,
            &mut site,
        );
        accepted.extend(certificates);
    }
    (optimized, accepted)
}

fn root(slice: &Expression) -> Option<usize> {
    match slice.kind {
        ExpressionKind::SharedSlice(local) | ExpressionKind::MutableSlice(local) => Some(local),
        ExpressionKind::Local(local) if matches!(slice.ty, Type::Slice(..)) => Some(local),
        _ => None,
    }
}

/// Canonical loop facts: `(index local, storage root)` when the loop is `0..root.len()`.
fn canonical(statement: &Statement) -> Option<(usize, usize)> {
    let Statement::For {
        index, start, end, ..
    } = statement
    else {
        return None;
    };
    let ExpressionKind::Integer(0) = start.kind else {
        return None;
    };
    let ExpressionKind::Length(slice) = &end.kind else {
        return None;
    };
    Some((*index, root(slice)?))
}

/// `(index local, storage root)` for each enclosing canonical loop.
type Facts = (usize, usize);
type Visitor<'a> = dyn FnMut(&Expression, &[Facts]) + 'a;

/// Visits every `IndexChecked` site in a fixed order with the stack of enclosing
/// canonical loop facts.
fn visit_block(block: &Block, loops: &mut Vec<(usize, usize)>, visit: &mut Visitor) {
    for statement in &block.statements {
        visit_statement(statement, loops, visit);
    }
}

fn visit_statement(statement: &Statement, loops: &mut Vec<(usize, usize)>, visit: &mut Visitor) {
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
            start, end, body, ..
        } => {
            visit_expression(start, loops, visit);
            visit_expression(end, loops, visit);
            let facts = canonical(statement);
            if let Some(facts) = facts {
                loops.push(facts);
            }
            visit_block(body, loops, visit);
            if facts.is_some() {
                loops.pop();
            }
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

fn visit_expression(expression: &Expression, loops: &mut Vec<(usize, usize)>, visit: &mut Visitor) {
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
    if matches!(expression.kind, ExpressionKind::IndexChecked { .. }) {
        visit(expression, loops);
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

fn load_facts(expression: &Expression) -> Option<(usize, usize)> {
    let ExpressionKind::IndexChecked { slice, index } = &expression.kind else {
        return None;
    };
    let ExpressionKind::Local(index) = index.kind else {
        return None;
    };
    Some((index, root(slice)?))
}

/// Candidate generator: proposes every load whose shape looks discharged.
pub fn propose(function_number: usize, function: &Function) -> Vec<Certificate> {
    let mut output = Vec::new();
    let mut site = 0;
    visit_block(&function.body, &mut Vec::new(), &mut |load, loops| {
        if let Some((index, root)) = load_facts(load)
            && loops.contains(&(index, root))
        {
            output.push(Certificate {
                function: function_number,
                site,
                index,
                root,
            });
        }
        site += 1;
    });
    output
}

/// Proof checker: replays a certificate against the original function, reconstructing
/// every fact from the IR instead of trusting the certificate's claims.
pub fn verify(function: &Function, certificate: &Certificate) -> bool {
    let index_ok = function
        .locals
        .get(certificate.index)
        .is_some_and(|local| !local.mutable && local.ty == Type::Scalar(crate::ir::Scalar::Usize));
    let root_ok = function
        .locals
        .get(certificate.root)
        .is_some_and(|local| match local.ty {
            Type::Array(..) => true,
            Type::Slice(..) => !local.mutable,
            _ => false,
        });
    if !index_ok || !root_ok {
        return false;
    }
    let mut site = 0;
    let mut valid = false;
    visit_block(&function.body, &mut Vec::new(), &mut |load, loops| {
        if site == certificate.site {
            valid = load_facts(load) == Some((certificate.index, certificate.root))
                && loops.contains(&(certificate.index, certificate.root));
        }
        site += 1;
    });
    valid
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
    if let ExpressionKind::IndexChecked { .. } = expression.kind {
        let current = *site;
        *site += 1;
        if certificates
            .iter()
            .any(|certificate| certificate.site == current)
        {
            let ExpressionKind::IndexChecked { slice, index } =
                std::mem::replace(&mut expression.kind, ExpressionKind::Unit)
            else {
                unreachable!()
            };
            expression.kind = ExpressionKind::IndexProven { slice, index };
        }
    }
}
