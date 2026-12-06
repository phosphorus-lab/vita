//! A successful unsigned comparison against the length of a live array proves
//! the same index inside its effect-free arm. Reject the whole region if an
//! assignment, call, destructor or shared write can invalidate the operands.
use super::{
    Binary, Block, Expression, ExpressionKind as E, Function, Scalar, Statement as S, Type,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Index {
    Slot(usize),
    Constant(i128),
}

fn index(value: &Expression) -> Option<Index> {
    if value.ty != Type::Scalar(Scalar::Usize) {
        return None;
    }
    match &value.kind {
        E::Integer(n) if Scalar::Usize.fits(*n) => Some(Index::Constant(*n)),
        E::Local(slot) => Some(Index::Slot(*slot)),
        E::CellRead(child) if child.ty == Type::Cell(Scalar::Usize) => match child.kind {
            E::Local(slot) => Some(Index::Slot(slot)),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Bound {
    array: usize,
    index: Index,
}

impl Bound {
    fn condition(guard: &Expression, taken: bool) -> Option<Self> {
        let E::Compare {
            operation,
            left,
            right,
        } = &guard.kind
        else {
            return None;
        };
        let (at, size) = match (operation, taken) {
            (Binary::Less, true) | (Binary::GreaterEqual, false) => (left, right),
            (Binary::Greater, true) | (Binary::LessEqual, false) => (right, left),
            _ => return None,
        };
        let E::CellArrayLength(map) = &size.kind else {
            return None;
        };
        let E::Local(array) = map.kind else {
            return None;
        };
        (size.ty == Type::Scalar(Scalar::Usize) && matches!(map.ty, Type::CellArray(..))).then_some(
            Self {
                array,
                index: index(at)?,
            },
        )
    }

    pub(super) fn prove(
        f: &Function,
        guard: &Expression,
        taken: bool,
        block: &Block,
        tail: Option<&Expression>,
    ) -> Option<Self> {
        let proof = Self::condition(guard, taken)?;
        proof.verify(f, guard, taken, block, tail).then_some(proof)
    }

    fn verify(
        &self,
        f: &Function,
        guard: &Expression,
        taken: bool,
        block: &Block,
        tail: Option<&Expression>,
    ) -> bool {
        Self::condition(guard, taken).as_ref() == Some(self)
            && guard.ty == Type::Scalar(Scalar::Bool)
            && f.locals
                .get(self.array)
                .is_some_and(|l| matches!(l.ty, Type::CellArray(..)) && l.drop.is_none())
            && match self.index {
                Index::Constant(_) => true,
                Index::Slot(slot) => f.locals.get(slot).is_some_and(|l| {
                    matches!(
                        l.ty,
                        Type::Scalar(Scalar::Usize) | Type::Cell(Scalar::Usize)
                    ) && l.drop.is_none()
                }),
            }
            && block
                .locals
                .iter()
                .all(|&slot| f.locals.get(slot).is_some_and(|l| l.drop.is_none()))
            && block.statements.iter().all(|stmt| match stmt {
                S::Initialize { local, value } | S::Assign { local, value } => {
                    *local != self.array
                        && self.index != Index::Slot(*local)
                        && f.locals
                            .get(*local)
                            .is_some_and(|l| l.drop.is_none() && l.ty.scalar().is_some())
                        && pure(value)
                }
                S::Evaluate(value) | S::Return(value) | S::Print { value, .. } => pure(value),
                _ => false,
            })
            && tail.is_none_or(pure)
    }

    pub(super) fn covers(self, slot: usize, at: &Expression) -> bool {
        self.array == slot && index(at) == Some(self.index)
    }
}

fn pure(value: &Expression) -> bool {
    match &value.kind {
        E::Integer(_) | E::Boolean(_) | E::Local(_) | E::Unit | E::Text(_) => true,
        E::CellNew(v)
        | E::CellRead(v)
        | E::CellAccess { cell: v, .. }
        | E::Not(v)
        | E::CheckedNegate(v)
        | E::CellArrayLength(v)
        | E::CellRecordField { receiver: v, .. } => pure(v),
        E::CheckedBinary { left, right, .. }
        | E::BinaryProven { left, right, .. }
        | E::Logical { left, right, .. }
        | E::Compare { left, right, .. }
        | E::CellArrayIndex {
            array: left,
            index: right,
        } => pure(left) && pure(right),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::diagnostic::Span;

    #[test]
    fn rejects_forged_array_index_and_branch_direction() {
        let scalar = Type::Scalar(Scalar::Usize);
        let expr = |ty, kind| Expression {
            ty,
            kind,
            span: Span { line: 1, column: 1 },
        };
        let slot = expr(
            Type::CellArray(Box::new(Type::Cell(Scalar::Bool)), None),
            E::Local(0),
        );
        let length = expr(scalar.clone(), E::CellArrayLength(Box::new(slot)));
        let guard = expr(
            Type::Scalar(Scalar::Bool),
            E::Compare {
                operation: Binary::Less,
                left: Box::new(expr(scalar, E::Integer(2))),
                right: Box::new(length),
            },
        );
        let block = Block {
            statements: vec![],
            locals: vec![],
            returns: false,
        };
        let f = Function {
            name: "f".into(),
            locals: vec![vita_core::ir::Local {
                name: "a".into(),
                ty: Type::CellArray(Box::new(Type::Cell(Scalar::Bool)), None),
                mutable: false,
                drop: None,
            }],
            parameters: vec![0],
            receiver: false,
            result: Type::Unit,
            body: block.clone(),
        };
        let proof = Bound::prove(&f, &guard, true, &block, None).unwrap();
        assert!(!proof.verify(&f, &guard, false, &block, None));
        assert!(!Bound { array: 1, ..proof }.verify(&f, &guard, true, &block, None));
        assert!(
            !Bound {
                index: Index::Constant(3),
                ..proof
            }
            .verify(&f, &guard, true, &block, None)
        );
    }
}
