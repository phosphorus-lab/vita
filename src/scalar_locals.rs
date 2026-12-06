//! Verified promotion of nonescaping, unshared redesign scalar bindings.
//!
//! Promote only cells created from raw values or acquired from other promoted
//! bindings. Every read of such a binding must consume a raw value, copy it to
//! another promoted binding, or release it. Identity and shared mutation remain
//! observable for cells outside this proof.
use crate::ir::{
    Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, Program, Statement,
    Type,
};
use std::fmt;

pub const RULE: &str = "scalar-locals/v2";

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

/// Start with every eligible local and discard candidates that the rewrite
/// cannot represent by value. Removing a candidate may expose further aliases.
pub fn propose(program: &Program) -> Option<Certificate> {
    propose_for(program, program.entry)
}

fn propose_for(program: &Program, index: usize) -> Option<Certificate> {
    let function = program.functions.get(index)?;
    if function.receiver
        || !matches!(
            function.result,
            Type::Unit | Type::Scalar(_) | Type::Cell(_)
        )
    {
        return None;
    }
    let mut certificate = Certificate {
        function: index,
        locals: function
            .locals
            .iter()
            .enumerate()
            .filter_map(|(index, local)| {
                (eligible(local) && !function.parameters.contains(&index)).then_some(index)
            })
            .collect(),
    };
    while !certificate.locals.is_empty() {
        match rewrite(function, &certificate.locals) {
            Ok(_) => return Some(certificate),
            Err(Rejected::Local(local)) => {
                let position = certificate.locals.binary_search(&local).ok()?;
                certificate.locals.remove(position);
            }
            Err(Rejected::Borrowed) => return None,
        }
    }
    None
}

fn eligible(local: &crate::ir::Local) -> bool {
    local.drop.is_none() && matches!(local.ty, Type::Cell(scalar) if !scalar.managed_bytes())
}

/// Replay the checked rewrite against the original program. A profile, the
/// candidate generator, and the certificate itself supply no semantic facts.
pub fn verify(program: &Program, certificate: &Certificate) -> bool {
    verified_function(program, certificate).is_some()
}

pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    let mut result = program.clone();
    let mut certificates = Vec::new();
    for index in 0..program.functions.len() {
        if let Some(certificate) = propose_for(program, index)
            && let Some(function) = verified_function(program, &certificate)
        {
            result.functions[index] = function;
            certificates.push(certificate);
        }
    }
    (result, certificates)
}

fn verified_function(program: &Program, certificate: &Certificate) -> Option<Function> {
    if certificate.locals.is_empty() || !certificate.locals.windows(2).all(|pair| pair[0] < pair[1])
    {
        return None;
    }
    let function = program.functions.get(certificate.function)?;
    if function.receiver
        || !matches!(
            function.result,
            Type::Unit | Type::Scalar(_) | Type::Cell(_)
        )
        || certificate.locals.iter().any(|&local| {
            function.parameters.contains(&local)
                || !function.locals.get(local).is_some_and(eligible)
        })
    {
        return None;
    }
    rewrite(function, &certificate.locals).ok()
}

fn rewrite(function: &Function, locals: &[usize]) -> Result<Function, Rejected> {
    let mut result = function.clone();
    let mut promoted = vec![false; result.locals.len()];
    for &local in locals {
        let Type::Cell(scalar) = result.locals[local].ty else {
            unreachable!("validated promoted local type");
        };
        result.locals[local].ty = Type::Scalar(scalar);
        promoted[local] = true;
    }
    Rewriter { promoted }.block(&mut result.body)?;
    Ok(result)
}

enum Rejected {
    Local(usize),
    Borrowed,
}

struct Rewriter {
    promoted: Vec<bool>,
}

impl Rewriter {
    fn is_promoted(&self, local: usize) -> bool {
        self.promoted[local]
    }

    fn require_unpromoted(&self, local: usize) -> Result<(), Rejected> {
        if self.is_promoted(local) {
            return Err(Rejected::Local(local));
        }
        Ok(())
    }

    fn block(&self, block: &mut Block) -> Result<(), Rejected> {
        let original = std::mem::take(&mut block.statements);
        block.statements.reserve(original.len());
        for mut statement in original {
            match &mut statement {
                Statement::ReleaseCell(local) if self.is_promoted(*local) => continue,
                Statement::ReleaseCell(_) => {}
                Statement::Drop(local) => self.require_unpromoted(*local)?,
                Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                    if self.is_promoted(*local) {
                        self.value_cell(value).map_err(|error| match error {
                            Rejected::Borrowed => Rejected::Local(*local),
                            other => other,
                        })?;
                    } else {
                        self.expression(value)?;
                    }
                }
                Statement::CellUpdate {
                    local,
                    value,
                    shared,
                } => {
                    if *shared {
                        self.require_unpromoted(*local)?;
                    }
                    self.expression(value)?;
                    if self.is_promoted(*local) {
                        statement = Statement::Assign {
                            local: *local,
                            value: value.clone(),
                        };
                    }
                }
                Statement::CellArrayUpdate {
                    local,
                    index,
                    value,
                    ..
                } => {
                    self.require_unpromoted(*local)?;
                    self.expression(index)?;
                    self.expression(value)?;
                }
                Statement::CellPathRebind {
                    local, path, value, ..
                }
                | Statement::CellPathUpdate {
                    local, path, value, ..
                } => {
                    self.require_unpromoted(*local)?;
                    self.path(path)?;
                    self.expression(value)?;
                }
                Statement::SetField { local, value, .. } => {
                    self.require_unpromoted(*local)?;
                    self.expression(value)?;
                }
                Statement::Store {
                    slice,
                    index,
                    value,
                    ..
                } => {
                    self.expression(slice)?;
                    self.expression(index)?;
                    self.expression(value)?;
                }
                Statement::Evaluate(value)
                | Statement::Print { value, .. }
                | Statement::Return(value) => self.expression(value)?,
                Statement::Match { value, arms } => {
                    self.expression(value)?;
                    for arm in arms {
                        for &local in arm.bindings.iter().flatten() {
                            self.require_unpromoted(local)?;
                        }
                        self.block(&mut arm.body)?;
                    }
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
                    index,
                    start,
                    end,
                    body,
                    ..
                } => {
                    self.require_unpromoted(*index)?;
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
            }
            block.statements.push(statement);
        }
        Ok(())
    }

    fn path(&self, path: &mut [CellProjection]) -> Result<(), Rejected> {
        for projection in path {
            match projection {
                CellProjection::Field(_) => {}
                CellProjection::Index(index) => self.expression(index)?,
            }
        }
        Ok(())
    }

    /// Convert a cell-producing expression to a raw value only when its
    /// result can never alias nonpromoted storage, even across branches.
    fn value_cell(&self, expression: &mut Expression) -> Result<(), Rejected> {
        let Type::Cell(scalar) = expression.ty else {
            return Err(Rejected::Borrowed);
        };
        match &mut expression.kind {
            ExpressionKind::Local(local) if self.is_promoted(*local) => {}
            ExpressionKind::CellNew(value) => {
                self.expression(value)?;
                *expression = (**value).clone();
                return Ok(());
            }
            // A directly unwrapped parse owns a fresh scalar payload. An unwrap
            // from a named Result could instead expose an existing shared cell.
            ExpressionKind::UnwrapResult(result)
                if matches!(result.kind, ExpressionKind::Primitive {
                    op: crate::ir::PrimitiveOp::Parse(parsed), ..
                } if parsed == scalar && !scalar.managed_bytes()) =>
            {
                self.expression(result)?;
                expression.kind = ExpressionKind::CellRead(Box::new(expression.clone()));
            }
            ExpressionKind::CellAccess {
                cell,
                shared: false,
            } => {
                self.value_cell(cell)?;
                *expression = (**cell).clone();
                return Ok(());
            }
            ExpressionKind::ReleaseCells { value, locals } => {
                self.value_cell(value)?;
                locals.retain(|&local| !self.is_promoted(local));
                if locals.is_empty() {
                    *expression = (**value).clone();
                    return Ok(());
                }
            }
            ExpressionKind::BlockValue { block, value } => {
                self.block(block)?;
                self.value_cell(value)?;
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
                self.value_cell(then_value)?;
                self.block(else_block)?;
                self.value_cell(else_value)?;
            }
            _ => return Err(Rejected::Borrowed),
        }
        expression.ty = Type::Scalar(scalar);
        Ok(())
    }

    fn expression(&self, expression: &mut Expression) -> Result<(), Rejected> {
        use ExpressionKind::*;
        match &mut expression.kind {
            Integer(_) | Text(_) | ReadInput { .. } | Boolean(_) | Unit | ThreadCount => {}
            Local(local)
            | Move(local)
            | SharedSlice(local)
            | MutableSlice(local)
            | IncrementProven(local) => self.require_unpromoted(*local)?,
            CellRead(cell) => {
                if let Type::Scalar(scalar) = expression.ty
                    && !scalar.managed_bytes()
                {
                    let mut raw = (**cell).clone();
                    if self.value_cell(&mut raw).is_ok() {
                        *expression = raw;
                        return Ok(());
                    }
                }
                self.expression(cell)?;
            }
            ReleaseCells { value, locals } => {
                self.expression(value)?;
                locals.retain(|&local| !self.is_promoted(local));
                if locals.is_empty() {
                    *expression = (**value).clone();
                }
            }
            Try(value, locals) => {
                self.expression(value)?;
                for &local in locals.iter() {
                    self.require_unpromoted(local)?;
                }
            }
            CellNew(value)
            | CellAccess { cell: value, .. }
            | CellGrant(value)
            | CTextCall { value, .. }
            | UnwrapResult(value)
            | CellArrayLength(value)
            | Length(value)
            | CheckedNegate(value)
            | Not(value)
            | CellRecordField {
                receiver: value, ..
            }
            | Field { base: value, .. } => {
                self.expression(value)?;
            }
            CellArrayNew(values)
            | CellRecordNew(values)
            | Array(values)
            | Construct(values)
            | Parallel { args: values, .. }
            | Time { args: values, .. }
            | Sync { args: values }
            | Primitive { args: values, .. }
            | Storage { args: values, .. }
            | Variant { values, .. }
            | Call {
                arguments: values, ..
            } => {
                for value in values {
                    self.expression(value)?;
                }
            }
            CellMethodCall {
                callee,
                receiver,
                arguments,
                ..
            } => {
                match receiver {
                    CellReceiver::Place { local, path } => {
                        self.require_unpromoted(*local)?;
                        self.path(path)?;
                    }
                    CellReceiver::Value(value) => self.expression(value)?,
                }
                for argument in arguments {
                    self.expression(argument)?;
                }
                if let crate::ir::ReceiverCallee::Staged { binding, body } = callee {
                    self.require_unpromoted(*binding)?;
                    self.expression(body)?;
                }
            }
            CheckArrayLength {
                array: left,
                length: right,
                ..
            }
            | CellArrayIndex {
                array: left,
                index: right,
            }
            | IndexChecked {
                slice: left,
                index: right,
            }
            | IndexProven {
                slice: left,
                index: right,
            }
            | CheckedBinary { left, right, .. }
            | Compare { left, right, .. }
            | Logical { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)?;
            }
            CellArraySlice { array, start, end } => {
                self.expression(array)?;
                self.expression(start)?;
                self.expression(end)?;
            }
            BlockValue { block, value } => {
                self.block(block)?;
                self.expression(value)?;
            }
            IfValue {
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
        }
        Ok(())
    }
}
