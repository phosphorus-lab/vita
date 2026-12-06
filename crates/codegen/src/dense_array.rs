//! Dense storage for frame-local numeric arrays whose element cells are never exposed.

use super::{PACKED_I32, aggregate, managed_borrow};
use std::collections::BTreeMap;
use vita_core::ir::{
    Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, ReceiverCallee,
    Scalar, Statement, Type,
};

const ENTRY_STACK_BUDGET: usize = 64 * 1024;
const CALLABLE_STACK_BUDGET: usize = 1024;

pub(super) struct DenseArray {
    pub(super) scalar: Scalar,
    pub(super) values: Vec<i128>,
    byte_sized: bool,
}

impl DenseArray {
    pub(super) fn storage_bits(&self) -> u32 {
        if self.byte_sized {
            8
        } else {
            self.scalar.bits()
        }
    }
}

pub(super) fn frame_arrays(
    function: &Function,
    is_entry: bool,
    allow_floats: bool,
) -> BTreeMap<usize, DenseArray> {
    let mut arrays = BTreeMap::new();
    let mut initializers = BTreeMap::new();
    // Only a top-level literal initialization can introduce a candidate. Any
    // later whole-array assignment, even another literal, rejects the slot.
    for (ordinal, statement) in function.body.statements.iter().enumerate() {
        let Statement::Initialize { local, value } = statement else {
            continue;
        };
        if arrays.contains_key(local)
            || function.parameters.contains(local)
            || function.locals[*local].drop.is_some()
        {
            continue;
        }
        let Type::CellArray(element, _) = &function.locals[*local].ty else {
            continue;
        };
        let Type::Cell(scalar) = **element else {
            continue;
        };
        if !dense_scalar(scalar) || scalar.floating() && !allow_floats {
            continue;
        }
        let value = match &value.kind {
            ExpressionKind::CellAccess {
                cell,
                shared: false,
            } => cell,
            _ => value,
        };
        let ExpressionKind::CellArrayNew(elements) = &value.kind else {
            continue;
        };
        if elements.is_empty() || elements.len() > ENTRY_STACK_BUDGET {
            continue;
        }
        let values = elements.iter().map(|element| literal(element, scalar));
        if let Some(values) = values.collect::<Option<Vec<_>>>() {
            let byte_sized = scalar.integer() && values.iter().all(|&value| is_byte(value));
            arrays.insert(
                *local,
                DenseArray {
                    scalar,
                    values,
                    byte_sized,
                },
            );
            initializers.insert(*local, ordinal);
        }
    }
    if !arrays.is_empty() {
        let mut audit = Audit {
            arrays,
            captures: Vec::new(),
            leaf: function.locals.iter().all(|local| local.drop.is_none()),
            record: None,
            managed: None,
        };
        for (ordinal, statement) in function.body.statements.iter().enumerate() {
            if let Statement::Initialize { local, .. } = statement
                && initializers.get(local) == Some(&ordinal)
            {
                continue;
            }
            audit.statement(statement);
        }
        // Select in slot order. Use physical width after the write audit:
        // no later phase can enlarge the chosen representation.
        // A leaf cannot re-enter Vita, so the larger frame cannot accumulate
        // through recursion. Keep the small budget for other callables.
        let mut remaining = if is_entry || audit.leaf {
            ENTRY_STACK_BUDGET
        } else {
            CALLABLE_STACK_BUDGET
        };
        audit.arrays.retain(|_, array| {
            let bytes = array.values.len() * (array.storage_bits() as usize / 8);
            if bytes > remaining {
                return false;
            }
            remaining -= bytes;
            true
        });
        return audit.arrays;
    }
    arrays
}

pub(super) fn word_local(expression: &Expression) -> Option<usize> {
    match expression.kind {
        ExpressionKind::Local(local) if expression.ty == Type::Scalar(Scalar::Usize) => Some(local),
        _ => None,
    }
}

pub(super) fn fresh_element(expression: &Expression) -> Option<&Expression> {
    if let Type::Cell(scalar) = expression.ty
        && dense_scalar(scalar)
        && let ExpressionKind::CellNew(value) = &expression.kind
        && value.ty == Type::Scalar(scalar)
    {
        return Some(value);
    }
    None
}

pub(super) fn byte_literal(expression: &Expression) -> bool {
    matches!(expression.kind, ExpressionKind::Integer(value) if is_byte(value))
}

fn is_byte(value: i128) -> bool {
    (0..=255).contains(&value)
}

fn dense_scalar(scalar: Scalar) -> bool {
    matches!(scalar, PACKED_I32 | Scalar::Usize | Scalar::Float(32 | 64))
}

fn literal(expression: &Expression, scalar: Scalar) -> Option<i128> {
    let value = fresh_element(expression)?;
    if value.ty != Type::Scalar(scalar) {
        return None;
    }
    match &value.kind {
        ExpressionKind::Integer(value) => Some(*value),
        ExpressionKind::CheckedNegate(operand) if scalar.floating() => {
            let ExpressionKind::Integer(bits) = operand.kind else {
                return None;
            };
            Some(bits ^ (1i128 << (scalar.bits() - 1)))
        }
        _ => None,
    }
}

pub(super) fn direct_read(cell: &Expression) -> Option<(usize, &Expression, &Expression)> {
    let ExpressionKind::CellArrayIndex { array, index } = &cell.kind else {
        return None;
    };
    if matches!(cell.ty, Type::Cell(scalar) if dense_scalar(scalar))
        && let Some(local) = direct_local(array)
    {
        return Some((local, array, index));
    }
    None
}

// A last-use annotation releases the slot after acquiring its value.
fn direct_local(array: &Expression) -> Option<usize> {
    match &array.kind {
        ExpressionKind::Local(local) => Some(*local),
        ExpressionKind::ReleaseCells { value, .. } => direct_local(value),
        _ => None,
    }
}

pub(super) fn audit_record(
    function: &Function,
    local: usize,
    initializer: Option<usize>,
    read_only: bool,
    borrows: &aggregate::Borrows,
) -> bool {
    let mut audit = Audit {
        arrays: BTreeMap::new(),
        captures: Vec::new(),
        leaf: false,
        record: Some(RecordAudit {
            local,
            read_only,
            borrows,
        }),
        managed: None,
    };
    for (ordinal, statement) in function.body.statements.iter().enumerate() {
        if Some(ordinal) == initializer {
            let Statement::Initialize { value, .. } = statement else {
                unreachable!()
            };
            for field in aggregate::initializer(value).unwrap() {
                audit.expression(field);
            }
        } else {
            audit.statement(statement);
        }
        if audit.record.is_none() {
            return false;
        }
    }
    true
}

pub(super) fn audit_managed(
    function: &Function,
    local: usize,
    summaries: &managed_borrow::Summaries,
) -> bool {
    let mut audit = Audit {
        arrays: BTreeMap::new(),
        captures: Vec::new(),
        leaf: false,
        record: None,
        managed: Some(managed_borrow::Audit::new(local, summaries)),
    };
    audit.block(&function.body);
    audit.managed.is_some()
}

struct RecordAudit<'a> {
    local: usize,
    read_only: bool,
    borrows: &'a aggregate::Borrows,
}

struct Audit<'a> {
    arrays: BTreeMap<usize, DenseArray>,
    captures: Vec<usize>,
    leaf: bool,
    record: Option<RecordAudit<'a>>,
    managed: Option<managed_borrow::Audit<'a>>,
}

impl Audit<'_> {
    fn reject(&mut self, local: usize) {
        self.arrays.remove(&local);
        if self
            .managed
            .as_ref()
            .is_some_and(|borrow| borrow.aliases(local))
        {
            self.managed = None;
        }
        if self
            .record
            .as_ref()
            .is_some_and(|record| record.local == local)
        {
            self.record = None;
        }
    }

    // A candidate starts narrow only if its complete literal fits. Such an
    // array stays narrow only when every write in the function is a byte
    // literal. Checked arithmetic on loaded elements still uses their type.
    fn write(&mut self, local: usize, value: &Expression, compound: bool) {
        if self
            .record
            .as_ref()
            .is_some_and(|record| record.local == local)
        {
            self.reject(local);
        }
        if self.captures.contains(&local)
            || self
                .managed
                .as_ref()
                .is_some_and(|borrow| borrow.aliases(local))
        {
            self.reject(local);
        }
        if let Some(array) = self.arrays.get_mut(&local)
            && (compound || !byte_literal(value))
        {
            array.byte_sized = false;
        }
    }

    // Managed indexed access captures the original base before evaluating
    // operands. A write to that same local inside an operand can detach its
    // live map or selected cell from the captured one.
    fn captured(&mut self, local: usize, visit: impl FnOnce(&mut Self)) {
        self.captures.push(local);
        visit(self);
        self.captures.pop();
    }

    fn block(&mut self, block: &Block) {
        for statement in &block.statements {
            self.statement(statement);
        }
    }

    fn path(&mut self, path: &[CellProjection]) {
        for projection in path {
            if let CellProjection::Index(index) = projection {
                self.expression(index);
            }
        }
    }

    fn statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Initialize { local, value }
            | Statement::Assign { local, value }
            | Statement::CellUpdate { local, value, .. }
            | Statement::SetField { local, value, .. } => {
                self.reject(*local);
                self.expression(value);
            }
            Statement::CellArrayUpdate {
                local,
                index,
                value,
                compound,
                ..
            } => {
                self.write(*local, value, compound.is_some());
                self.captured(*local, |audit| {
                    audit.expression(index);
                    audit.expression(value);
                });
            }
            Statement::CellPathUpdate {
                local,
                path,
                value,
                compound,
                ..
            } => {
                if matches!(path.as_slice(), [CellProjection::Field(_)])
                    && self.record.as_ref().is_some_and(|record| {
                        record.local == *local
                            && !record.read_only
                            && !self.captures.contains(local)
                    })
                {
                    self.captured(*local, |audit| audit.expression(value));
                    return;
                }
                if matches!(path.as_slice(), [CellProjection::Index(_)]) {
                    self.write(*local, value, compound.is_some());
                } else {
                    self.reject(*local);
                }
                self.captured(*local, |audit| {
                    audit.path(path);
                    audit.expression(value);
                });
            }
            Statement::CellPathRebind {
                local,
                path,
                value,
                shared,
                ..
            } => {
                if !*shared
                    && matches!(path.as_slice(), [CellProjection::Field(_)])
                    && self.record.as_ref().is_some_and(|record| {
                        record.local == *local
                            && !record.read_only
                            && !self.captures.contains(local)
                    })
                    && let ExpressionKind::CellNew(payload) = &value.kind
                {
                    self.captured(*local, |audit| audit.expression(payload));
                    return;
                }
                // Binding an already-existing cell into an array makes its
                // identity observable through the original owner.
                if !*shared
                    && matches!(path.as_slice(), [CellProjection::Index(_)])
                    && let Some(payload) = fresh_element(value)
                {
                    self.write(*local, payload, false);
                } else {
                    self.reject(*local);
                }
                self.captured(*local, |audit| {
                    audit.path(path);
                    audit.expression(value);
                });
            }
            Statement::Store {
                slice,
                index,
                value,
                ..
            } => {
                self.expression(slice);
                self.expression(index);
                self.expression(value);
            }
            Statement::Return(value)
            | Statement::Evaluate(value)
            | Statement::Print { value, .. } => {
                self.expression(value);
            }
            Statement::Match { value, arms } => {
                let matched =
                    managed_borrow::managed_match(value) && self.managed_projection(value);
                if !matched {
                    self.expression(value);
                }
                for arm in arms {
                    let mut aliases = Vec::new();
                    for &local in arm.bindings.iter().flatten() {
                        if matched && let Some(borrow) = &mut self.managed {
                            if borrow.add(local) {
                                aliases.push(local);
                            }
                        } else {
                            self.reject(local);
                        }
                    }
                    self.block(&arm.body);
                    if let Some(borrow) = &mut self.managed {
                        for local in aliases {
                            borrow.remove(local);
                        }
                    }
                }
            }
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                self.expression(condition);
                self.block(then_block);
                self.block(else_block);
            }
            Statement::For {
                index,
                start,
                end,
                body,
                ..
            } => {
                self.reject(*index);
                self.expression(start);
                self.expression(end);
                self.block(body);
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expression(condition);
                self.block(body);
            }
            Statement::Loop { body, .. } | Statement::Block(body) => self.block(body),
            Statement::Drop(local) => self.reject(*local),
            Statement::ReleaseCell(_) | Statement::Break | Statement::Continue => {}
        }
    }

    fn audit_operands(&mut self, operands: Vec<&Expression>) {
        for operand in operands {
            self.expression(operand);
        }
    }

    fn managed_projection(&mut self, expression: &Expression) -> bool {
        let Some(operands) = self
            .managed
            .as_ref()
            .and_then(|borrow| borrow.projection(expression))
        else {
            return false;
        };
        self.audit_operands(operands);
        true
    }

    fn read(&mut self, cell: &Expression) {
        if self.managed_projection(cell) {
            return;
        }
        if aggregate::field_read(cell).is_some_and(|(local, _, _)| {
            self.record
                .as_ref()
                .is_some_and(|record| record.local == local)
        }) {
            return;
        }
        if let Some((local, _, index)) = direct_read(cell) {
            self.captured(local, |audit| audit.expression(index));
        } else if let ExpressionKind::ReleaseCells { value, .. } = &cell.kind {
            self.read(value);
        } else {
            self.expression(cell);
        }
    }

    fn expression(&mut self, expression: &Expression) {
        use ExpressionKind::*;
        if matches!(
            expression.kind,
            Call { .. } | Parallel { .. } | CTextCall { .. } | CellMethodCall { .. }
        ) {
            self.leaf = false;
        }
        match &expression.kind {
            Local(local)
            | Move(local)
            | SharedSlice(local)
            | MutableSlice(local)
            | IncrementProven(local) => {
                self.reject(*local);
            }
            CellRead(cell) if matches!(expression.ty, Type::Scalar(_)) => self.read(cell),
            Call {
                function,
                arguments,
            } => {
                for (ordinal, argument) in arguments.iter().enumerate() {
                    if let Some(operands) = self
                        .managed
                        .as_ref()
                        .and_then(|borrow| borrow.forwarded(*function, ordinal, argument))
                    {
                        self.audit_operands(operands);
                        continue;
                    }
                    if self.record.as_ref().is_some_and(|record| {
                        record
                            .borrows
                            .get(function)
                            .is_some_and(|borrow| borrow.ordinal == ordinal)
                            && aggregate::local(argument) == Some(record.local)
                    }) {
                        let local = self.record.as_ref().unwrap().local;
                        // A later argument must not change what an earlier
                        // argument's managed reference would observe.
                        self.captured(local, |audit| {
                            for arg in &arguments[ordinal + 1..] {
                                audit.expression(arg);
                            }
                        });
                        break;
                    }
                    self.expression(argument);
                }
            }
            Parallel { args, .. }
            | Storage { args, .. }
            | Primitive { args, .. }
            | Sync { args }
            | Time { args, .. }
            | CellArrayNew(args)
            | CellRecordNew(args)
            | Array(args)
            | Construct(args)
            | Variant { values: args, .. } => {
                for arg in args {
                    self.expression(arg);
                }
            }
            // Reading a direct array's fixed length never exposes its storage or identities.
            CellArrayLength(value) if self.managed_projection(value) => {}
            CellArrayLength(value) if matches!(value.kind, Local(_)) => {}
            CTextCall { value, .. }
            | CellNew(value)
            | ReleaseCells { value, .. }
            | CellRead(value)
            | CellRecordField {
                receiver: value, ..
            }
            | CellArrayLength(value)
            | UnwrapResult(value)
            | CellAccess { cell: value, .. }
            | CellGrant(value)
            | Field { base: value, .. }
            | Try(value, _)
            | Length(value)
            | CheckedNegate(value)
            | Not(value) => self.expression(value),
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
                self.expression(left);
                self.expression(right);
            }
            CellArraySlice { array, start, end } => {
                self.expression(array);
                self.expression(start);
                self.expression(end);
            }
            BlockValue { block, value } => {
                self.block(block);
                self.expression(value);
            }
            IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                self.expression(condition);
                self.block(then_block);
                self.expression(then_value);
                self.block(else_block);
                self.expression(else_value);
            }
            CellMethodCall {
                callee,
                receiver,
                arguments,
                ..
            } => {
                match receiver {
                    CellReceiver::Place { local, path } => {
                        self.reject(*local);
                        self.path(path);
                    }
                    CellReceiver::Value(value) => self.expression(value),
                }
                for arg in arguments {
                    self.expression(arg);
                }
                if let ReceiverCallee::Staged { binding, body } = callee {
                    self.reject(*binding);
                    self.expression(body);
                }
            }
            Integer(_) | Text(_) | ThreadCount | ReadInput { .. } | Boolean(_) | Unit => {}
        }
    }
}
