//! Verified promotion of nonescaping, unshared redesign scalar bindings.
//!
//! Promote only cells created from raw values or acquired from other promoted
//! bindings. A promoted string must have a fresh cell on each binding, and
//! its unboxed descriptor keeps the ownership and cleanup of the original
//! binding. Identity and shared mutation remain observable for other cells.
use crate::ir::{
    Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, Program, Scalar,
    Statement, Type,
};
use crate::scalar_abi::Target;
use std::{cell::Cell, fmt};

pub const RULE: &str = "scalar-locals/v3";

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
    if !matches!(
        function.result,
        Type::Unit | Type::Scalar(_) | Type::Cell(_)
    ) {
        return None;
    }
    let mut certificate = Certificate {
        function: index,
        locals: function
            .locals
            .iter()
            .enumerate()
            .filter_map(|(index, local)| {
                (eligible_local(local) && !function.parameters.contains(&index)).then_some(index)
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

fn eligible_plain(local: &crate::ir::Local) -> bool {
    local.drop.is_none() && matches!(local.ty, Type::Cell(scalar) if !scalar.managed_bytes())
}

fn eligible_local(local: &crate::ir::Local) -> bool {
    eligible_plain(local) || local.drop.is_none() && local.ty == Type::Cell(Scalar::Str)
}

/// Replay the checked rewrite against the original program. A profile, the
/// candidate generator, and the certificate itself supply no semantic facts.
pub fn verify(program: &Program, certificate: &Certificate) -> bool {
    verified_function(program, certificate).is_some()
}

pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    let mut result = program.clone();
    let mut certificates = Vec::new();
    for (index, output) in result.functions.iter_mut().enumerate() {
        if let Some(certificate) = propose_for(program, index)
            && let Some(function) = verified_function(program, &certificate)
        {
            *output = function;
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
    if !matches!(
        function.result,
        Type::Unit | Type::Scalar(_) | Type::Cell(_)
    ) || certificate.locals.iter().any(|&local| {
        function.parameters.contains(&local)
            || !function.locals.get(local).is_some_and(eligible_local)
    }) {
        return None;
    }
    rewrite(function, &certificate.locals).ok()
}

fn rewrite(function: &Function, locals: &[usize]) -> Result<Function, Rejected> {
    rewrite_body(function, locals, &[], false, None).map(|(function, _)| function)
}

/// An unchanged body under promotion contains no observable use of the cell.
pub(crate) fn unused_cell(function: &Function, local: usize) -> bool {
    function.locals.get(local).is_some_and(eligible_plain)
        && rewrite(function, &[local]).is_ok_and(|rewritten| rewritten.body == function.body)
}

/// Reuse the nonescaping-local proof under an ABI that supplies ungranted
/// values for each parameter and consumes the result by value.
pub(crate) fn abi_candidate(function: &Function, variant: usize) -> Option<Target> {
    let erased_receiver = empty_closure_receiver(function).is_some();
    if function.receiver && !erased_receiver
        || !function.body.returns
        || (0..function.parameters.len()).any(|ordinal| function.consumes_octet_parameter(ordinal))
    {
        return None;
    }
    let scalar_result = matches!(function.result, Type::Cell(scalar) if !scalar.managed_bytes());
    let scalar_parameters: Vec<_> = function
        .parameters
        .iter()
        .skip(usize::from(erased_receiver))
        .map(|&id| function.locals.get(id).is_some_and(eligible_plain))
        .collect();
    (scalar_result || scalar_parameters.iter().any(|&scalar| scalar)).then_some(Target {
        variant,
        erased_receiver,
        scalar_parameters,
        scalar_result,
    })
}

pub(crate) fn rewrite_abi(
    function: &Function,
    requested: &Target,
    raw_calls: &[Option<Target>],
) -> Option<(Function, bool, Target)> {
    let allowed = abi_candidate(function, requested.variant)?;
    if requested.erased_receiver != allowed.erased_receiver
        || requested.scalar_parameters.len() != allowed.scalar_parameters.len()
        || requested.scalar_result && !allowed.scalar_result
        || requested
            .scalar_parameters
            .iter()
            .zip(&allowed.scalar_parameters)
            .any(|(&requested, &allowed)| requested && !allowed)
    {
        return None;
    }
    let mut target = requested.clone();
    let receiver = empty_closure_receiver(function);
    let parameters = &function.parameters[usize::from(target.erased_receiver)..];
    let mut locals: Vec<_> = function
        .locals
        .iter()
        .enumerate()
        .filter_map(|(id, local)| {
            let by_value = parameters
                .iter()
                .position(|&param| param == id)
                .is_none_or(|ordinal| target.scalar_parameters[ordinal]);
            (eligible_plain(local) && by_value).then_some(id)
        })
        .collect();
    while target.scalar_result || target.scalar_parameters.iter().any(|&scalar| scalar) {
        match rewrite_body(function, &locals, raw_calls, target.scalar_result, receiver) {
            Ok((function, fresh)) => return Some((function, fresh, target)),
            Err(Rejected::Local(local)) => {
                let index = locals.binary_search(&local).ok()?;
                locals.remove(index);
                if let Some(ordinal) = parameters.iter().position(|&param| param == local) {
                    target.scalar_parameters[ordinal] = false;
                }
            }
            Err(Rejected::Borrowed) if target.scalar_result => target.scalar_result = false,
            Err(_) => return None,
        }
    }
    None
}

/// A captureless invocation can omit the receiver only after replay verifies
/// that the body never accesses it. Capturing closures keep their receiver ABI.
fn empty_closure_receiver(function: &Function) -> Option<usize> {
    let &receiver = function.parameters.first()?;
    let local = function.locals.get(receiver)?;
    (function.receiver
        && function.name.starts_with("#method:#closure")
        && function.name.ends_with(":invoke")
        && local.drop.is_none()
        && matches!(&local.ty, Type::CellRecord { name, fields }
            if name.starts_with("#closure") && fields.is_empty()))
    .then_some(receiver)
}

fn rewrite_body(
    function: &Function,
    locals: &[usize],
    raw_calls: &[Option<Target>],
    raw_result: bool,
    erased_receiver: Option<usize>,
) -> Result<(Function, bool), Rejected> {
    let mut result = function.clone();
    let mut promoted = vec![Promotion::None; result.locals.len()];
    for &local in locals {
        let Type::Cell(scalar) = result.locals[local].ty else {
            unreachable!("validated promoted local type");
        };
        result.locals[local].ty = Type::Scalar(scalar);
        promoted[local] = if scalar == Scalar::Str {
            Promotion::Text
        } else {
            Promotion::Plain
        };
    }
    if let Some(receiver) = erased_receiver {
        promoted[receiver] = Promotion::Plain;
        result.parameters.remove(0);
        result.receiver = false;
    }
    let fresh_result = Cell::new(true);
    Rewriter {
        promoted,
        raw_calls,
        raw_result,
        fresh_result: &fresh_result,
    }
    .block(&mut result.body)?;
    if raw_result && let Type::Cell(scalar) = result.result {
        result.result = Type::Scalar(scalar);
    }
    let fresh = raw_result && fresh_result.get();
    Ok((result, fresh))
}

enum Rejected {
    Local(usize),
    Borrowed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Promotion {
    None,
    Plain,
    Text,
}

struct Rewriter<'a> {
    promoted: Vec<Promotion>,
    raw_calls: &'a [Option<Target>],
    raw_result: bool,
    fresh_result: &'a Cell<bool>,
}

impl Rewriter<'_> {
    fn is_promoted(&self, local: usize) -> bool {
        self.promoted[local] != Promotion::None
    }

    fn needs_release(&self, local: usize) -> bool {
        self.promoted[local] != Promotion::Plain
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
                Statement::ReleaseCell(local) if !self.needs_release(*local) => continue,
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
                    if *shared || self.promoted[*local] == Promotion::Text {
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
                Statement::Return(value) if self.raw_result && value.ty != Type::Unit => {
                    self.fresh_result
                        .set(self.fresh_result.get() && fresh_cell(value));
                    self.value_cell(value)?;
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
            ExpressionKind::Local(local) if self.promoted[*local] == Promotion::Plain => {}
            ExpressionKind::Call {
                function,
                arguments,
            } => {
                let target = self
                    .raw_calls
                    .get(*function)
                    .and_then(Option::as_ref)
                    .filter(|target| target.scalar_result)
                    .ok_or(Rejected::Borrowed)?;
                self.call_arguments(arguments, target)?;
                *function = target.variant;
            }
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
                locals.retain(|&local| self.needs_release(local));
                if locals.is_empty() {
                    *expression = (**value).clone();
                    return Ok(());
                }
            }
            ExpressionKind::BlockValue { block, value } => {
                self.block(block)?;
                self.branch_cell(block, value, scalar)?;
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
                self.branch_cell(then_block, then_value, scalar)?;
                self.block(else_block)?;
                self.branch_cell(else_block, else_value, scalar)?;
            }
            _ => return Err(Rejected::Borrowed),
        }
        expression.ty = Type::Scalar(scalar);
        Ok(())
    }

    fn call_arguments(
        &self,
        arguments: &mut [Expression],
        target: &Target,
    ) -> Result<(), Rejected> {
        if arguments.len() != target.scalar_parameters.len() {
            return Err(Rejected::Borrowed);
        }
        for (argument, &scalar) in arguments.iter_mut().zip(&target.scalar_parameters) {
            if scalar {
                // A convertible cell is fresh or belongs entirely to this
                // promoted frame. Neither later argument code nor a retained
                // managed argument can alias it through external storage.
                self.value_cell(argument)?;
            } else {
                self.expression(argument)?;
            }
        }
        Ok(())
    }

    fn branch_cell(
        &self,
        block: &Block,
        value: &mut Expression,
        scalar: Scalar,
    ) -> Result<(), Rejected> {
        if (self.raw_result || scalar == Scalar::Str) && block.returns {
            value.ty = Type::Scalar(scalar);
            value.kind = ExpressionKind::Unit;
            Ok(())
        } else {
            self.value_cell(value)
        }
    }

    /// Keep a string descriptor owned while its consumer evaluates. The
    /// original cell read snapshots the contents before later operands run.
    fn text_read(&self, expression: &mut Expression) -> Result<(), Rejected> {
        match &mut expression.kind {
            ExpressionKind::Local(local) if self.promoted[*local] == Promotion::Text => {}
            ExpressionKind::CellAccess {
                cell,
                shared: false,
            } => {
                self.text_read(cell)?;
                *expression = (**cell).clone();
                return Ok(());
            }
            ExpressionKind::ReleaseCells { value, locals } => {
                self.text_read(value)?;
                locals.retain(|&local| self.needs_release(local));
                if locals.is_empty() {
                    *expression = (**value).clone();
                    return Ok(());
                }
            }
            _ => return Err(Rejected::Borrowed),
        }
        expression.ty = Type::Scalar(Scalar::Str);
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
                    && (scalar == Scalar::Str || !scalar.managed_bytes())
                {
                    let mut raw = (**cell).clone();
                    let changed = if scalar == Scalar::Str {
                        self.text_read(&mut raw).is_ok()
                    } else {
                        self.value_cell(&mut raw).is_ok()
                    };
                    if changed {
                        *expression = raw;
                        return Ok(());
                    }
                }
                self.expression(cell)?;
            }
            ReleaseCells { value, locals } => {
                self.expression(value)?;
                locals.retain(|&local| self.needs_release(local));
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
            Call {
                function,
                arguments,
            } => {
                if let Some(target) = self
                    .raw_calls
                    .get(*function)
                    .and_then(Option::as_ref)
                    .filter(|target| !target.scalar_result)
                {
                    let mut values = arguments.clone();
                    if self.call_arguments(&mut values, target).is_ok() {
                        *arguments = values;
                        *function = target.variant;
                        return Ok(());
                    }
                }
                for value in arguments {
                    self.expression(value)?;
                }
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
            | Variant { values, .. } => {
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
            | BinaryProven { left, right, .. }
            | Compare { left, right, .. }
            | Logical { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)?;
            }
            CellArraySlice {
                array, start, end, ..
            } => {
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

fn fresh_cell(value: &Expression) -> bool {
    match &value.kind {
        ExpressionKind::CellNew(_) => true,
        ExpressionKind::CellAccess {
            cell,
            shared: false,
        }
        | ExpressionKind::ReleaseCells { value: cell, .. } => fresh_cell(cell),
        ExpressionKind::BlockValue { block, value } => block.returns || fresh_cell(value),
        ExpressionKind::IfValue {
            then_block,
            then_value,
            else_block,
            else_value,
            ..
        } => {
            (then_block.returns || fresh_cell(then_value))
                && (else_block.returns || fresh_cell(else_value))
        }
        _ => false,
    }
}
