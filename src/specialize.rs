//! Milestone 4: one guarded parameter-specialization template, `param-const/v1`.
//!
//! When a profile shows that a scalar parameter `p` of function `f` almost always
//! receives the value `c`, the candidate generator proposes:
//!
//! ```text
//! fn f(.., p, ..) { if p == c { return f#p=c(.., p, ..) } else { <original body> } }
//! fn f#p=c(.., p, ..) { <original body with every read of p replaced by c> }
//! ```
//!
//! The guard is a pure comparison of an immutable parameter with a constant, so it
//! cannot fail or have effects. Under the guard, substituting reads of an immutable
//! local by its known value preserves values, effects and failure order. The
//! original body is kept verbatim as the fallback. `verify` replays the rewrite from
//! the original IR and accepts only an exact structural match.

use crate::ir::{
    Binary, Block, Expression, ExpressionKind, Function, Program, Scalar, Statement, Type,
};
use crate::profile::Profile;
use std::fmt;

pub const RULE: &str = "param-const/v1";
pub const MINIMUM_CALLS: u64 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub function: usize,
    pub parameter: usize,
    pub value: i128,
    /// Observed (not proven) share of calls that took the fast path, in percent.
    pub observed_percent: u64,
}

impl fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(
            formatter,
            "{RULE} function={} parameter={} value={} observed={}%",
            self.function, self.parameter, self.value, self.observed_percent
        )
    }
}

/// Candidate generator: dominant observed scalar arguments (≥ 80% of ≥ 8 calls).
pub fn propose(program: &Program, profile: &Profile) -> Vec<Certificate> {
    let mut output = Vec::new();
    for (&(function, parameter), values) in &profile.values {
        let total = profile
            .calls
            .get(&(function, parameter))
            .copied()
            .unwrap_or(0);
        let Some((&value, &count)) = values.iter().max_by_key(|(_, count)| **count) else {
            continue;
        };
        if total >= MINIMUM_CALLS
            && function != program.entry
            && count.saturating_mul(5) >= total.saturating_mul(4)
            && !output
                .iter()
                .any(|other: &Certificate| other.function == function)
        {
            output.push(Certificate {
                function,
                parameter,
                value,
                observed_percent: count.saturating_mul(100) / total.max(1),
            });
        }
    }
    output
}

fn parameter_scalar(function: &Function, certificate: &Certificate) -> Option<(usize, Scalar)> {
    let local = *function.parameters.get(certificate.parameter)?;
    let info = &function.locals[local];
    let Type::Scalar(scalar) = info.ty else {
        return None;
    };
    if !scalar.integer() && scalar != Scalar::Bool
        || info.mutable
        || !scalar.fits(certificate.value)
        || writes(&function.body, local)
    {
        return None;
    }
    // This scalar-only rule does not specialize expressions containing effectful blocks.
    let mut body = function.body.clone();
    let mut has_value_block = false;
    map_block(&mut body, &mut |expression| {
        has_value_block |= matches!(
            expression.kind,
            ExpressionKind::IfValue { .. } | ExpressionKind::BlockValue { .. }
        );
    });
    if has_value_block {
        return None;
    }
    if scalar == Scalar::Bool && !matches!(certificate.value, 0 | 1) {
        return None;
    }
    Some((local, scalar))
}

fn constant(scalar: Scalar, value: i128, span: crate::diagnostic::Span) -> Expression {
    Expression {
        ty: Type::Scalar(scalar),
        kind: if scalar == Scalar::Bool {
            ExpressionKind::Boolean(value == 1)
        } else {
            ExpressionKind::Integer(value)
        },
        span,
    }
}

/// The exact fast-path body: the original with reads of `local` replaced by the value.
fn substituted(function: &Function, local: usize, scalar: Scalar, value: i128) -> Block {
    let mut body = function.body.clone();
    map_block(&mut body, &mut |expression| {
        if matches!(expression.kind, ExpressionKind::Local(read) if read == local) {
            *expression = constant(scalar, value, expression.span);
        }
    });
    body
}

/// Applies verified certificates, appending fast-path functions after the originals.
pub fn apply(program: &Program, certificates: &[Certificate]) -> (Program, Vec<Certificate>) {
    let mut output = program.clone();
    let mut accepted = Vec::new();
    for certificate in certificates {
        let Some(original) = program.functions.get(certificate.function) else {
            continue;
        };
        if certificate.function == program.entry || original.result == Type::Unit {
            continue;
        }
        let Some((local, scalar)) = parameter_scalar(original, certificate) else {
            continue;
        };
        let fast_index = output.functions.len();
        let mut fast = original.clone();
        fast.name = format!(
            "{}#{}={}",
            original.name, original.locals[local].name, certificate.value
        );
        fast.body = substituted(original, local, scalar, certificate.value);
        let guarded = guarded(original, local, scalar, certificate.value, fast_index);
        if !verify(original, &guarded, &fast, fast_index, certificate) {
            continue;
        }
        output.functions[certificate.function] = guarded;
        output.functions.push(fast);
        accepted.push(certificate.clone());
    }
    (output, accepted)
}

fn guarded(
    original: &Function,
    local: usize,
    scalar: Scalar,
    value: i128,
    fast_index: usize,
) -> Function {
    let span = original
        .body
        .statements
        .first()
        .map(statement_span)
        .unwrap_or_default();
    let read = |local: usize| Expression {
        ty: original.locals[local].ty.clone(),
        kind: ExpressionKind::Local(local),
        span,
    };
    let condition = Expression {
        ty: Type::Scalar(Scalar::Bool),
        kind: ExpressionKind::Compare {
            operation: Binary::Equal,
            left: Box::new(read(local)),
            right: Box::new(constant(scalar, value, span)),
        },
        span,
    };
    let call = Expression {
        ty: original.result.clone(),
        kind: ExpressionKind::Call {
            function: fast_index,
            arguments: original
                .parameters
                .iter()
                .map(|&local| read(local))
                .collect(),
        },
        span,
    };
    let mut function = original.clone();
    function.body = Block {
        statements: vec![Statement::If {
            condition,
            then_block: Block {
                statements: vec![Statement::Return(call)],
                locals: Vec::new(),
                returns: true,
            },
            else_block: original.body.clone(),
        }],
        locals: Vec::new(),
        returns: true,
    };
    function
}

/// Proof checker: rebuilds the expected guarded function and fast path from the
/// original IR and requires exact structural equality with the proposed pair.
pub fn verify(
    original: &Function,
    guarded_function: &Function,
    fast: &Function,
    fast_index: usize,
    certificate: &Certificate,
) -> bool {
    let Some((local, scalar)) = parameter_scalar(original, certificate) else {
        return false;
    };
    if original.result == Type::Unit || !original.body.returns {
        return false;
    }
    let expected_fast = substituted(original, local, scalar, certificate.value);
    let expected_guarded = guarded(original, local, scalar, certificate.value, fast_index);
    fast.parameters == original.parameters
        && fast.result == original.result
        && fast.receiver == original.receiver
        && format!("{:?}", fast.locals) == format!("{:?}", original.locals)
        && format!("{:?}", fast.body) == format!("{expected_fast:?}")
        && guarded_function.parameters == original.parameters
        && guarded_function.receiver == original.receiver
        && format!("{:?}", guarded_function.locals) == format!("{:?}", original.locals)
        && format!("{:?}", guarded_function.body) == format!("{:?}", expected_guarded.body)
}

fn statement_span(statement: &Statement) -> crate::diagnostic::Span {
    match statement {
        Statement::Initialize { value, .. }
        | Statement::Assign { value, .. }
        | Statement::CellUpdate { value, .. }
        | Statement::Return(value)
        | Statement::Evaluate(value)
        | Statement::Print { value, .. }
        | Statement::Match { value, .. } => value.span,
        Statement::If { condition, .. } | Statement::While { condition, .. } => condition.span,
        Statement::SetField { span, .. }
        | Statement::CellPathUpdate { span, .. }
        | Statement::CellPathRebind { span, .. }
        | Statement::CellArrayUpdate { span, .. }
        | Statement::Store { span, .. }
        | Statement::For { span, .. }
        | Statement::Loop { span, .. } => *span,
        Statement::Break
        | Statement::Continue
        | Statement::Drop(_)
        | Statement::ReleaseCell(_)
        | Statement::Block(_) => Default::default(),
    }
}

/// True when any statement assigns to `local` (defensive: the checker forbids it).
fn writes(block: &Block, local: usize) -> bool {
    block.statements.iter().any(|statement| match statement {
        Statement::Initialize { local: target, .. }
        | Statement::Assign { local: target, .. }
        | Statement::SetField { local: target, .. } => *target == local,
        Statement::For { index, body, .. } => *index == local || writes(body, local),
        Statement::If {
            then_block,
            else_block,
            ..
        } => writes(then_block, local) || writes(else_block, local),
        Statement::While { body, .. } | Statement::Loop { body, .. } | Statement::Block(body) => {
            writes(body, local)
        }
        Statement::Match { arms, .. } => arms
            .iter()
            .any(|arm| arm.bindings.contains(&Some(local)) || writes(&arm.body, local)),
        _ => false,
    })
}

pub(crate) fn map_block(block: &mut Block, visit: &mut dyn FnMut(&mut Expression)) {
    for statement in &mut block.statements {
        match statement {
            Statement::Initialize { value, .. }
            | Statement::Assign { value, .. }
            | Statement::CellUpdate { value, .. }
            | Statement::SetField { value, .. }
            | Statement::Return(value)
            | Statement::Evaluate(value)
            | Statement::Print { value, .. } => map_expression(value, visit),
            Statement::CellPathUpdate { path, value, .. }
            | Statement::CellPathRebind { path, value, .. } => {
                for projection in path {
                    if let crate::ir::CellProjection::Index(index) = projection {
                        map_expression(index, visit);
                    }
                }
                map_expression(value, visit);
            }
            Statement::CellArrayUpdate { index, value, .. } => {
                map_expression(index, visit);
                map_expression(value, visit);
            }
            Statement::Store {
                slice,
                index,
                value,
                ..
            } => {
                map_expression(slice, visit);
                map_expression(index, visit);
                map_expression(value, visit);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                map_expression(condition, visit);
                map_block(then_block, visit);
                map_block(else_block, visit);
            }
            Statement::For {
                start, end, body, ..
            } => {
                map_expression(start, visit);
                map_expression(end, visit);
                map_block(body, visit);
            }
            Statement::While {
                condition, body, ..
            } => {
                map_expression(condition, visit);
                map_block(body, visit);
            }
            Statement::Loop { body, .. } | Statement::Block(body) => map_block(body, visit),
            Statement::Match { value, arms } => {
                map_expression(value, visit);
                for arm in arms {
                    map_block(&mut arm.body, visit);
                }
            }
            Statement::Break
            | Statement::Continue
            | Statement::Drop(_)
            | Statement::ReleaseCell(_) => {}
        }
    }
}

pub(crate) fn map_expression(expression: &mut Expression, visit: &mut dyn FnMut(&mut Expression)) {
    match &mut expression.kind {
        ExpressionKind::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            match receiver {
                crate::ir::CellReceiver::Value(value) => map_expression(value, visit),
                crate::ir::CellReceiver::Place { path, .. } => {
                    for projection in path {
                        if let crate::ir::CellProjection::Index(index) = projection {
                            map_expression(index, visit);
                        }
                    }
                }
            }
            for argument in arguments {
                map_expression(argument, visit);
            }
            if let crate::ir::ReceiverCallee::Staged { body, .. } = callee {
                map_expression(body, visit);
            }
        }

        ExpressionKind::BlockValue { block, value } => {
            map_block(block, visit);
            map_expression(value, visit);
        }
        ExpressionKind::IfValue {
            condition,
            then_block,
            then_value,
            else_block,
            else_value,
        } => {
            map_expression(condition, visit);
            map_block(then_block, visit);
            map_expression(then_value, visit);
            map_block(else_block, visit);
            map_expression(else_value, visit);
        }
        ExpressionKind::Parallel { args: values, .. }
        | ExpressionKind::Time { args: values, .. }
        | ExpressionKind::Sync { args: values }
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
            .for_each(|value| map_expression(value, visit)),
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
        | ExpressionKind::Not(value) => map_expression(value, visit),
        ExpressionKind::CheckArrayLength {
            array,
            length: index,
            ..
        }
        | ExpressionKind::CellArrayIndex { array, index } => {
            map_expression(array, visit);
            map_expression(index, visit);
        }
        ExpressionKind::CellArraySlice {
            array, start, end, ..
        } => {
            map_expression(array, visit);
            map_expression(start, visit);
            map_expression(end, visit);
        }
        ExpressionKind::IndexChecked { slice, index }
        | ExpressionKind::IndexProven { slice, index } => {
            map_expression(slice, visit);
            map_expression(index, visit);
        }
        ExpressionKind::CheckedBinary { left, right, .. }
        | ExpressionKind::BinaryProven { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Logical { left, right, .. } => {
            map_expression(left, visit);
            map_expression(right, visit);
        }
        ExpressionKind::Integer(_)
        | ExpressionKind::Text(_)
        | ExpressionKind::ReadInput { .. }
        | ExpressionKind::Boolean(_)
        | ExpressionKind::Unit
        | ExpressionKind::Local(_)
        | ExpressionKind::Move(_)
        | ExpressionKind::SharedSlice(_)
        | ExpressionKind::MutableSlice(_)
        | ExpressionKind::IncrementProven(_)
        | ExpressionKind::ThreadCount => {}
    }
    visit(expression);
}
