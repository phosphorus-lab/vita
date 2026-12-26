//! Replay a pointwise loop certificate before emitting a guarded, vectorizable
//! loop. The checked path handles ranges outside the dense allocation.

use super::{
    Binary, Block, CellProjection, Emitter, Expression, ExpressionKind as E, Scalar,
    Statement as S, Type, dense_array,
};
use std::collections::BTreeMap;

const WORD: Type = Type::Scalar(Scalar::Usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Literal(i128),
    Local(usize),
}

impl Bound {
    fn read(emitter: &Emitter<'_, '_>, expr: &Expression) -> Option<Self> {
        if expr.ty != WORD {
            return None;
        }
        match expr.kind {
            E::Integer(value) if Scalar::Usize.fits(value) => Some(Self::Literal(value)),
            E::Local(slot) if emitter.function.locals.get(slot)?.ty == WORD => {
                Some(Self::Local(slot))
            }
            E::CellArrayLength(ref array) if let E::Local(slot) = array.kind => Some(
                Self::Literal(emitter.dense_arrays.get(&slot)?.values.len() as i128),
            ),
            _ => None,
        }
    }

    fn uses(self, slot: usize) -> bool {
        self == Self::Local(slot)
    }

    fn emit(self, emitter: &mut Emitter<'_, '_>) -> String {
        match self {
            Self::Literal(n) => n.to_string(),
            Self::Local(slot) => emitter.value(format!("load i64, ptr %slot.{slot}")),
        }
    }
}

struct Domain<'a> {
    index: usize,
    start: Bound,
    end: Bound,
    body: &'a Block,
    statements: &'a [S],
}

impl<'a> Domain<'a> {
    fn read(emitter: &Emitter<'_, '_>, statement: &'a S) -> Option<Self> {
        match statement {
            S::For {
                index,
                start,
                end,
                body,
                ..
            } => Some(Self {
                index: *index,
                start: Bound::read(emitter, start)?,
                end: Bound::read(emitter, end)?,
                body,
                statements: &body.statements,
            }),
            S::While {
                condition, body, ..
            } => {
                let E::Compare {
                    operation: Binary::Less,
                    left,
                    right,
                } = &condition.kind
                else {
                    return None;
                };
                let index = dense_array::word_local(left)?;
                let (step, statements) = body.statements.split_last()?;
                if increment(step)? != index {
                    return None;
                }
                let end = Bound::read(emitter, right)?;
                if end.uses(index) {
                    return None;
                }
                Some(Self {
                    index,
                    start: Bound::Local(index),
                    end,
                    body,
                    statements,
                })
            }
            _ => None,
        }
    }
}

fn increment(statement: &S) -> Option<usize> {
    let S::Assign { local, value } = statement else {
        return None;
    };
    if value.ty != WORD {
        return None;
    }
    match &value.kind {
        E::IncrementProven(slot) if slot == local => Some(*local),
        E::CheckedBinary {
            operation: Binary::Add,
            left,
            right,
        }
        | E::BinaryProven {
            operation: Binary::Add,
            left,
            right,
        } if dense_array::word_local(left) == Some(*local)
            && right.ty == WORD
            && matches!(right.kind, E::Integer(1)) =>
        {
            Some(*local)
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Array {
    slot: usize,
    storage: u32,
}

impl Array {
    fn address(self, emitter: &mut Emitter<'_, '_>, index: &str) -> String {
        emitter.value(format!(
            "getelementptr inbounds i{}, ptr %slot.{}, i64 {index}",
            self.storage, self.slot
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Literal(i128),
    Index,
    Local(usize, u32),
    Temporary(usize),
    Load(Array, u32),
    Binary(u32, &'static str, Box<Value>, Box<Value>),
    FloatBinary(u32, &'static str, Box<Value>, Box<Value>),
}

impl Value {
    fn emit(
        &self,
        emitter: &mut Emitter<'_, '_>,
        index: &str,
        temporaries: &BTreeMap<usize, String>,
    ) -> String {
        match self {
            Self::Literal(n) => n.to_string(),
            Self::Index => index.to_owned(),
            Self::Local(slot, bits) => emitter.value(format!("load i{bits}, ptr %slot.{slot}")),
            Self::Temporary(slot) => temporaries[slot].clone(),
            Self::Load(array, bits) => {
                let address = array.address(emitter, index);
                let storage = array.storage;
                let value = emitter.value(format!("load i{storage}, ptr {address}"));
                if storage == *bits {
                    value
                } else {
                    emitter.value(format!("zext i{storage} {value} to i{bits}"))
                }
            }
            Self::Binary(bits, op, left, right) => {
                let left = left.emit(emitter, index, temporaries);
                let right = right.emit(emitter, index, temporaries);
                emitter.value(format!("{op} i{bits} {left}, {right}"))
            }
            Self::FloatBinary(bits, op, left, right) => {
                let left = left.emit(emitter, index, temporaries);
                let right = right.emit(emitter, index, temporaries);
                let ty = super::scalars::float_type(*bits);
                let left = emitter.value(format!("bitcast i{bits} {left} to {ty}"));
                let right = emitter.value(format!("bitcast i{bits} {right} to {ty}"));
                let result = emitter.value(format!("{op} {ty} {left}, {right}"));
                emitter.value(format!("bitcast {ty} {result} to i{bits}"))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Operation {
    Write(Array, Value),
    Define(usize, Value),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Certificate {
    start: Bound,
    other_start: Option<Bound>,
    end: Bound,
    indices: Vec<usize>,
    maximum_end: usize,
    bodies: Vec<Vec<Operation>>,
}

impl Certificate {
    fn derive(emitter: &Emitter<'_, '_>, statements: &[S]) -> Option<Self> {
        let (first, tail) = statements.split_first()?;
        let first = Domain::read(emitter, first)?;
        let mut other_statements = tail.iter().filter(
            |s| !matches!(s, S::ReleaseCell(slot) if emitter.dense_arrays.contains_key(slot)),
        );
        let mut reset = None;
        let second = if let Some(next) = other_statements.next() {
            let next = match next {
                S::Initialize { local, value } | S::Assign { local, value } => {
                    reset = Some((*local, Bound::read(emitter, value)?));
                    other_statements.next()?
                }
                _ => next,
            };
            if other_statements.next().is_some() {
                return None;
            }
            let mut other = Domain::read(emitter, next)?;
            if let Some((slot, start)) = reset {
                if !matches!(next, S::While { .. }) || slot != other.index || start.uses(slot) {
                    return None;
                }
                other.start = start;
            }
            Some(other)
        } else if tail.is_empty() {
            None
        } else {
            return None;
        };
        if let Some(other) = &second
            && (other.index == first.index && reset.is_none()
                || first.end != other.end
                || first.end.uses(other.index)
                || first.end.uses(first.index)
                || other.index != first.index && first.start.uses(other.index)
                || other.start.uses(first.index))
        {
            return None;
        }
        let mut certificate = Self {
            start: first.start,
            other_start: second.as_ref().map(|other| other.start),
            end: first.end,
            indices: vec![first.index],
            maximum_end: usize::MAX,
            bodies: Vec::new(),
        };
        if let Some(other) = &second
            && other.index != first.index
        {
            certificate.indices.push(other.index);
        }
        for domain in std::iter::once(first).chain(second) {
            if emitter.function.locals.get(domain.index)?.ty != WORD || domain.body.returns {
                return None;
            }
            let mut analysis = Analysis {
                emitter,
                index: domain.index,
                induction_slots: &certificate.indices,
                maximum_end: usize::MAX,
                local_slots: &domain.body.locals,
                temporary_ranges: BTreeMap::new(),
            };
            for &local in domain
                .body
                .locals
                .iter()
                .filter(|&&local| local != domain.index)
            {
                let local = emitter.function.locals.get(local)?;
                if local.drop.is_some() || !local.ty.scalar().is_some_and(pointwise_scalar) {
                    return None;
                }
            }
            let operations: Vec<_> = domain
                .statements
                .iter()
                .map(|statement| analysis.statement(statement))
                .collect::<Option<_>>()?;
            if !operations
                .iter()
                .any(|op| matches!(op, Operation::Write(..)))
            {
                return None;
            }
            certificate.maximum_end = certificate.maximum_end.min(analysis.maximum_end);
            certificate.bodies.push(operations);
        }
        Some(certificate)
    }

    fn verify(&self, emitter: &Emitter<'_, '_>, statements: &[S]) -> bool {
        Self::derive(emitter, statements).as_ref() == Some(self)
    }

    /// Emit the fast path and leave the emitter at the checked fallback.
    /// Only direct indexing at the current induction value is admitted.
    /// Thus different iterations, including iterations in different bodies,
    /// touch disjoint elements. The checks that could fail in either body
    /// are proven or guarded before any effects run out of source order.
    fn emit(&self, emitter: &mut Emitter<'_, '_>) -> String {
        let preheader = emitter.fresh_label();
        let header = emitter.fresh_label();
        let complete = emitter.fresh_label();
        let checked = emitter.fresh_label();
        let joined = emitter.fresh_label();
        emitter.line(if self.other_start.is_some() {
            "; dense-loop fusion/v1"
        } else {
            "; dense-loop vectorize/v1"
        });
        let start = self.start.emit(emitter);
        let end = self.end.emit(emitter);
        let nonempty = emitter.value(format!("icmp ult i64 {start}, {end}"));
        let in_bounds = emitter.value(format!("icmp ule i64 {end}, {}", self.maximum_end));
        let valid = emitter.value(format!("and i1 {nonempty}, {in_bounds}"));
        let valid = if let Some(other) = self.other_start.filter(|start| *start != self.start) {
            let other = other.emit(emitter);
            let same_start = emitter.value(format!("icmp eq i64 {start}, {other}"));
            emitter.value(format!("and i1 {valid}, {same_start}"))
        } else {
            valid
        };
        emitter.conditional(&valid, &preheader, &checked);
        emitter.label(&preheader);
        emitter.branch(&header);

        emitter.label(&header);
        let next = format!("%dense.loop.next.{header}");
        let index = emitter.value(format!(
            "phi i64 [ {start}, %{preheader} ], [ {next}, %{header} ]"
        ));
        for body in &self.bodies {
            let mut temporaries = BTreeMap::new();
            for operation in body {
                match operation {
                    Operation::Define(slot, value) => {
                        let value = value.emit(emitter, &index, &temporaries);
                        temporaries.insert(*slot, value);
                    }
                    Operation::Write(array, value) => {
                        let value = value.emit(emitter, &index, &temporaries);
                        let address = array.address(emitter, &index);
                        emitter.line(format!("store i{} {value}, ptr {address}", array.storage));
                    }
                }
            }
        }
        emitter.line(format!("{next} = add nuw i64 {index}, 1"));
        let more = emitter.value(format!("icmp ult i64 {next}, {end}"));
        emitter.conditional(&more, &header, &complete);
        emitter.label(&complete);
        for slot in &self.indices {
            emitter.line(format!("store i64 {end}, ptr %slot.{slot}"));
        }
        emitter.branch(&joined);
        emitter.label(&checked);
        joined
    }
}

type Range = (i128, i128);
struct Analysis<'a, 'p, 'g> {
    emitter: &'a Emitter<'p, 'g>,
    index: usize,
    induction_slots: &'a [usize],
    maximum_end: usize,
    local_slots: &'a [usize],
    temporary_ranges: BTreeMap<usize, Range>,
}

impl Analysis<'_, '_, '_> {
    fn array(&mut self, slot: usize, at: &Expression, scalar: Scalar) -> Option<Array> {
        let dense = self.emitter.dense_arrays.get(&slot)?;
        if dense_array::word_local(at) != Some(self.index) || dense.scalar != scalar {
            return None;
        }
        self.maximum_end = self.maximum_end.min(dense.values.len());
        Some(Array {
            slot,
            storage: dense.storage_bits(),
        })
    }

    fn statement(&mut self, statement: &S) -> Option<Operation> {
        let (slot, at, rhs, compound) = match statement {
            S::CellArrayUpdate {
                local,
                index,
                value,
                compound,
                shared: false,
                ..
            } => (*local, index, value, *compound),
            S::CellPathUpdate {
                local,
                path,
                value,
                compound,
                shared: false,
                ..
            } => {
                let [CellProjection::Index(at)] = path.as_slice() else {
                    return None;
                };
                (*local, at.as_ref(), value, *compound)
            }
            S::CellPathRebind {
                local,
                path,
                value,
                shared: false,
                dynamic_shape_depth: 0,
                ..
            } => {
                let [CellProjection::Index(at)] = path.as_slice() else {
                    return None;
                };
                (
                    *local,
                    at.as_ref(),
                    dense_array::fresh_element(value)?,
                    None,
                )
            }
            S::Initialize { local, value } | S::Assign { local, value }
                if self.local_slots.contains(local) && !self.induction_slots.contains(local) =>
            {
                if self.emitter.function.locals.get(*local)?.ty != value.ty {
                    return None;
                }
                let (value, range) = self.expression(value)?;
                self.temporary_ranges.insert(*local, range);
                return Some(Operation::Define(*local, value));
            }
            _ => return None,
        };
        let scalar = rhs.ty.scalar()?;
        let array = self.array(slot, at, scalar)?;
        let (value, range) = self.expression(rhs)?;
        let (value, range) = if let Some(op) = compound {
            self.binary(
                scalar,
                op,
                (
                    Value::Load(array, scalar.bits()),
                    storage_range(array, scalar),
                ),
                (value, range),
            )?
        } else {
            (value, range)
        };
        let value = if array.storage != scalar.bits() {
            let Value::Literal(n) = value else {
                return None;
            };
            if range.0 < 0 || range.1 > 255 {
                return None;
            }
            Value::Literal(n)
        } else {
            value
        };
        Some(Operation::Write(array, value))
    }

    fn expression(&mut self, expr: &Expression) -> Option<(Value, Range)> {
        let scalar = expr.ty.scalar()?;
        if !pointwise_scalar(scalar) {
            return None;
        }
        let (value, range) = match &expr.kind {
            E::Integer(n) => (Value::Literal(*n), (*n, *n)),
            E::Local(slot) if *slot == self.index && scalar == Scalar::Usize => {
                (Value::Index, scalar.bounds())
            }
            E::Local(slot) if self.induction_slots.contains(slot) => return None,
            E::Local(slot) if self.local_slots.contains(slot) => {
                (Value::Temporary(*slot), *self.temporary_ranges.get(slot)?)
            }
            E::Local(slot) if self.emitter.function.locals.get(*slot)?.ty == expr.ty => {
                (Value::Local(*slot, scalar.bits()), value_bounds(scalar))
            }
            E::CellRead(cell) => {
                let (slot, base, at) = dense_array::direct_read(cell)?;
                if !matches!(base.kind, E::Local(_)) {
                    return None;
                }
                let array = self.array(slot, at, scalar)?;
                (
                    Value::Load(array, scalar.bits()),
                    storage_range(array, scalar),
                )
            }
            E::CheckedNegate(operand) if scalar.floating() && operand.ty == expr.ty => {
                let (value, _) = self.expression(operand)?;
                let bits = scalar.bits();
                (
                    Value::Binary(
                        bits,
                        "xor",
                        Box::new(value),
                        Box::new(Value::Literal(1i128 << (bits - 1))),
                    ),
                    value_bounds(scalar),
                )
            }
            E::CheckedBinary {
                operation,
                left,
                right,
            }
            | E::BinaryProven {
                operation,
                left,
                right,
            } if left.ty == expr.ty && right.ty == expr.ty => {
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                return self.binary(scalar, *operation, left, right);
            }
            _ => return None,
        };
        let (min, max) = value_bounds(scalar);
        (range.0 >= min && range.1 <= max).then_some((value, range))
    }

    fn binary(
        &self,
        scalar: Scalar,
        op: Binary,
        (left, (a, b)): (Value, Range),
        (right, (c, d)): (Value, Range),
    ) -> Option<(Value, Range)> {
        if scalar.floating() {
            let operation = match op {
                Binary::Add => "fadd",
                Binary::Subtract => "fsub",
                Binary::Multiply => "fmul",
                Binary::Divide => "fdiv",
                _ => return None,
            };
            // Each lane executes the ordinary IEEE operation in source order.
            // The bit representation also passes NaNs and signed zero unchanged.
            return Some((
                Value::FloatBinary(scalar.bits(), operation, Box::new(left), Box::new(right)),
                value_bounds(scalar),
            ));
        }
        let (operation, range) = match op {
            Binary::Add => ("add", (a.checked_add(c)?, b.checked_add(d)?)),
            Binary::Subtract => ("sub", (a.checked_sub(d)?, b.checked_sub(c)?)),
            Binary::Multiply => {
                let products = [
                    a.checked_mul(c)?,
                    a.checked_mul(d)?,
                    b.checked_mul(c)?,
                    b.checked_mul(d)?,
                ];
                ("mul", (*products.iter().min()?, *products.iter().max()?))
            }
            Binary::BitAnd if a >= 0 && c >= 0 => ("and", (0, b.min(d))),
            Binary::BitAnd => ("and", scalar.bounds()),
            Binary::BitOr => ("or", scalar.bounds()),
            Binary::BitXor => ("xor", scalar.bounds()),
            _ => return None,
        };
        (scalar.fits(range.0) && scalar.fits(range.1)).then_some((
            Value::Binary(scalar.bits(), operation, Box::new(left), Box::new(right)),
            range,
        ))
    }
}

fn pointwise_scalar(scalar: Scalar) -> bool {
    scalar.integer() && scalar.bits() <= 64 || matches!(scalar, Scalar::Float(32 | 64))
}

// Floating ranges describe the stored bit patterns, not numerical ordering.
fn value_bounds(scalar: Scalar) -> Range {
    if scalar.floating() {
        (0, (1i128 << scalar.bits()) - 1)
    } else {
        scalar.bounds()
    }
}

fn storage_range(array: Array, scalar: Scalar) -> Range {
    if array.storage == scalar.bits() {
        value_bounds(scalar)
    } else {
        (0, (1i128 << array.storage) - 1)
    }
}

pub(super) fn emit(emitter: &mut Emitter<'_, '_>, statements: &[S]) -> Option<(usize, String)> {
    if !emitter.globals.native_proofs
        || emitter.worker.is_some()
        || emitter.globals.auto_parallel
        || Domain::read(emitter, statements.first()?).is_none()
    {
        return None;
    }
    let mut meaningful = statements.iter().enumerate().skip(1).filter(|(_, statement)| {
        !matches!(statement, S::ReleaseCell(slot) if emitter.dense_arrays.contains_key(slot))
    });
    let mut fused_count = meaningful.next();
    if fused_count.is_some_and(|(_, s)| matches!(s, S::Initialize { .. } | S::Assign { .. })) {
        fused_count = meaningful.next();
    }
    for count in fused_count.map(|(i, _)| i + 1).into_iter().chain([1]) {
        let source = &statements[..count];
        if let Some(proof) = Certificate::derive(emitter, source)
            && proof.verify(emitter, source)
        {
            return Some((count, proof.emit(emitter)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::{
        diagnostic::Span,
        ir::{Function, Local, Program},
    };

    const SPAN: Span = Span::new(1, 1);

    fn expression(ty: Type, kind: E) -> Expression {
        Expression {
            ty,
            kind,
            span: SPAN,
        }
    }

    fn fill(index: usize) -> S {
        S::For {
            index,
            start: expression(WORD, E::Integer(0)),
            end: expression(WORD, E::Integer(16)),
            body: Block {
                statements: vec![S::CellArrayUpdate {
                    local: 0,
                    index: expression(WORD, E::Local(index)),
                    value: expression(WORD, E::Integer(1)),
                    compound: None,
                    shared: false,
                    span: SPAN,
                }],
                locals: vec![index],
                returns: false,
            },
            span: SPAN,
        }
    }

    #[test]
    fn replay_detects_forged_loop_domain_and_effects() {
        let element = Type::Cell(Scalar::Usize);
        let array = Type::CellArray(Box::new(element.clone()), Some(16));
        let local = |ty| Local {
            name: String::new(),
            ty,
            mutable: true,
            drop: None,
        };
        let statements = vec![
            S::Initialize {
                local: 0,
                value: expression(
                    array.clone(),
                    E::CellArrayNew(vec![
                        expression(
                            element,
                            E::CellNew(Box::new(expression(WORD, E::Integer(0),)))
                        );
                        16
                    ]),
                ),
            },
            fill(1),
            S::ReleaseCell(0),
            fill(2),
        ];
        let program = Program {
            source_files: Vec::new(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                receiver: false,
                result: Type::Unit,
                locals: vec![local(array), local(WORD), local(WORD)],
                body: Block {
                    statements,
                    locals: vec![0],
                    returns: false,
                },
            }],
            structs: vec![],
            entry: 0,
        };
        let function = &program.functions[0];
        let mut globals = super::super::Globals::default();
        let mut emitter = Emitter::new(&program, function, &mut globals, &[]);
        emitter.dense_arrays = dense_array::frame_arrays(function, true, true);
        let loops = &function.body.statements[1..];
        let proof = Certificate::derive(&emitter, loops).unwrap();
        assert!(proof.verify(&emitter, loops));

        let mut forged = Certificate::derive(&emitter, loops).unwrap();
        forged.maximum_end += 1;
        assert!(!forged.verify(&emitter, loops));
        forged.maximum_end = proof.maximum_end;
        forged.bodies[0].clear();
        assert!(!forged.verify(&emitter, loops));

        let mut edited = loops.to_vec();
        edited[1] = S::Drop(0);
        assert!(!proof.verify(&emitter, &edited));
        let mut edited = loops.to_vec();
        let S::For { body, .. } = &mut edited[2] else {
            unreachable!()
        };
        let S::CellArrayUpdate { index, .. } = &mut body.statements[0] else {
            unreachable!()
        };
        *index = expression(WORD, E::Integer(0));
        assert!(!proof.verify(&emitter, &edited));
    }
}
