//! Verified promotion of nonescaping, unshared redesign scalar bindings.
//!
//! Every permitted reference operation preserves the current scalar value. Cell
//! identity cannot be observed without a shared update or escape, so a binding
//! and its aliases can independently copy that value and ordinary writes still
//! change only the selected binding. Checked operations and control flow remain
//! in their original evaluation order.
use crate::ir::{Block, Expression, ExpressionKind, Function, Program, Scalar, Statement, Type};
use std::fmt;

pub const RULE: &str = "scalar-locals/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub function: usize,
    pub locals: Vec<usize>,
}

impl fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{RULE} function={} locals={:?}",
            self.function, self.locals
        )
    }
}

/// Propose all managed scalar locals of the entry function. This makes no
/// assumptions about the body's uses or effects.
pub fn propose(program: &Program) -> Option<Certificate> {
    let function = program.functions.get(program.entry)?;
    let locals: Vec<_> = function
        .locals
        .iter()
        .enumerate()
        .filter_map(|(index, local)| matches!(local.ty, Type::Cell(_)).then_some(index))
        .collect();
    (!locals.is_empty()).then_some(Certificate {
        function: program.entry,
        locals,
    })
}

/// Replay the checked rewrite against the original program. A profile, the
/// candidate generator, and the certificate itself supply no semantic facts.
pub fn verify(program: &Program, certificate: &Certificate) -> bool {
    verified_function(program, certificate).is_some()
}

pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    let mut result = program.clone();
    if let Some(certificate) = propose(program)
        && let Some(function) = verified_function(program, &certificate)
    {
        result.functions[certificate.function] = function;
        (result, vec![certificate])
    } else {
        (result, Vec::new())
    }
}

fn verified_function(program: &Program, certificate: &Certificate) -> Option<Function> {
    if certificate.function != program.entry || certificate.locals.is_empty() {
        return None;
    }
    let function = program.functions.get(certificate.function)?;
    if !function.parameters.is_empty()
        || function.receiver
        || !matches!(function.result, Type::Unit | Type::Scalar(_))
        || by_value(&function.result).is_none()
    {
        return None;
    }
    let mut claimed = certificate.locals.iter().copied();
    let mut original = function.clone();
    for (index, local) in original.locals.iter_mut().enumerate() {
        if local.drop.is_some() || local.ty == Type::Unit {
            return None;
        }
        if matches!(local.ty, Type::Cell(_)) && claimed.next() != Some(index) {
            return None;
        }
        local.ty = by_value(&local.ty)?;
    }
    if claimed.next().is_some() {
        return None;
    }
    Rewriter { function }.block(&mut original.body)?;
    Some(original)
}

fn by_value(ty: &Type) -> Option<Type> {
    match ty {
        Type::Scalar(scalar) | Type::Cell(scalar) if *scalar != Scalar::Str => {
            Some(Type::Scalar(*scalar))
        }
        Type::Unit => Some(Type::Unit),
        _ => None,
    }
}

struct Rewriter<'a> {
    function: &'a Function,
}

impl Rewriter<'_> {
    fn cell(&self, local: usize) -> bool {
        self.function
            .locals
            .get(local)
            .is_some_and(|local| matches!(local.ty, Type::Cell(_)))
    }

    fn block(&self, block: &mut Block) -> Option<()> {
        let original = std::mem::take(&mut block.statements);
        block.statements.reserve(original.len());
        for mut statement in original {
            match &mut statement {
                Statement::ReleaseCell(local) if self.cell(*local) => continue,
                Statement::CellUpdate {
                    local,
                    value,
                    shared: false,
                } if self.cell(*local) => {
                    self.expression(value)?;
                    statement = Statement::Assign {
                        local: *local,
                        value: value.clone(),
                    };
                }
                Statement::Initialize { value, .. }
                | Statement::Assign { value, .. }
                | Statement::Evaluate(value)
                | Statement::Print { value, .. } => self.expression(value)?,
                Statement::Return(value) if !matches!(value.ty, Type::Cell(_)) => {
                    self.expression(value)?;
                }
                Statement::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expression(condition)?;
                    self.block(then_block)?;
                    self.block(else_block)?;
                }
                Statement::For {
                    start, end, body, ..
                } => {
                    self.expression(start)?;
                    self.expression(end)?;
                    self.block(body)?;
                }
                Statement::While {
                    condition, body, ..
                } => {
                    self.expression(condition)?;
                    self.block(body)?;
                }
                Statement::Loop { body, .. } | Statement::Block(body) => self.block(body)?,
                Statement::Break | Statement::Continue => {}
                // Calls, shared updates, memory projections, and all other
                // unmodeled effects invalidate this scalar-only proof.
                _ => return None,
            }
            block.statements.push(statement);
        }
        Some(())
    }

    fn expression(&self, expression: &mut Expression) -> Option<()> {
        let scalar = by_value(&expression.ty)?;
        match &mut expression.kind {
            ExpressionKind::Integer(_)
            | ExpressionKind::Boolean(_)
            | ExpressionKind::Unit
            | ExpressionKind::Local(_)
            | ExpressionKind::IncrementProven(_) => {}
            ExpressionKind::CheckedNegate(value) | ExpressionKind::Not(value) => {
                self.expression(value)?;
            }
            ExpressionKind::CellNew(value)
            | ExpressionKind::CellRead(value)
            | ExpressionKind::CellAccess {
                cell: value,
                shared: false,
            } => {
                self.expression(value)?;
            }
            ExpressionKind::ReleaseCells { value, locals }
                if locals.iter().all(|&local| self.cell(local)) =>
            {
                self.expression(value)?;
            }
            ExpressionKind::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                self.expression(condition)?;
                self.block(then_block)?;
                self.expression(then_value)?;
                self.block(else_block)?;
                self.expression(else_value)?;
            }
            ExpressionKind::BlockValue { block, value } => {
                self.block(block)?;
                self.expression(value)?;
            }
            ExpressionKind::CheckedBinary { left, right, .. }
            | ExpressionKind::Compare { left, right, .. }
            | ExpressionKind::Logical { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)?;
            }
            _ => return None,
        }
        expression.ty = scalar;
        if matches!(
            expression.kind,
            ExpressionKind::CellNew(_)
                | ExpressionKind::CellRead(_)
                | ExpressionKind::CellAccess { .. }
                | ExpressionKind::ReleaseCells { .. }
        ) {
            let wrapper = std::mem::replace(&mut expression.kind, ExpressionKind::Unit);
            let inner = match wrapper {
                ExpressionKind::CellNew(value)
                | ExpressionKind::CellRead(value)
                | ExpressionKind::CellAccess { cell: value, .. }
                | ExpressionKind::ReleaseCells { value, .. } => value,
                _ => unreachable!("checked wrapper"),
            };
            *expression = *inner;
        }
        Some(())
    }
}
