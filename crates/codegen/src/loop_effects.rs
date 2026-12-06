//! Effects of a candidate region, collected recursively from Checked IR.
//! Each partition may read invariant storage and owns its local variables.
//! Writes need isolated storage and a proof of exclusive access per partition.
use super::{
    Binary, Block, CellProjection, Emitter, Expression, ExpressionKind as E, PACKED_I32,
    Statement as S, Type, dense_array,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Access {
    pub write: bool,
    /// At least one access cannot be assigned to a chunk from the induction variable alone.
    pub indirect: bool,
}

#[derive(Default)]
pub(super) struct Effects {
    pub arrays: BTreeMap<usize, Access>,
    pub locals: BTreeSet<usize>,
    pub captures: BTreeSet<usize>,
}

impl Effects {
    pub fn verify(
        ir: &Emitter<'_, '_>,
        index: usize,
        locals: &[usize],
        statements: &[S],
    ) -> Option<Self> {
        let mut analysis = Analysis {
            ir,
            index,
            effects: Self::default(),
        };
        analysis.region(locals, statements)?;
        analysis
            .effects
            .captures
            .retain(|slot| *slot != index && !analysis.effects.locals.contains(slot));
        analysis
            .effects
            .arrays
            .values()
            .any(|a| a.write)
            .then_some(analysis.effects)
    }
}

struct Analysis<'a, 'p, 'g> {
    ir: &'a Emitter<'p, 'g>,
    index: usize,
    effects: Effects,
}

fn plain_scalar(ty: &Type) -> bool {
    matches!(ty, Type::Scalar(s) if !s.managed_bytes())
}

impl Analysis<'_, '_, '_> {
    fn region(&mut self, locals: &[usize], statements: &[S]) -> Option<()> {
        for &slot in locals {
            let info = &self.ir.function.locals[slot];
            if slot == self.index || info.drop.is_some() || !plain_scalar(&info.ty) {
                return None;
            }
            self.effects.locals.insert(slot);
        }
        for statement in statements {
            self.statement(statement)?;
        }
        Some(())
    }

    fn block(&mut self, block: &Block) -> Option<()> {
        if block.returns {
            return None;
        }
        self.region(&block.locals, &block.statements)
    }

    fn access(&mut self, slot: usize, at: &Expression, write: bool) -> Option<()> {
        self.expression(at)?;
        // Managed i32 handles have a raw logical lookup and a CoW journal.
        // A runtime guard rejects write grants before any worker is started.
        if let Some(dense) = self.ir.dense_arrays.get(&slot) {
            if !dense.scalar.integer() {
                return None;
            }
        } else {
            let Type::CellArray(element, _) = &self.ir.function.locals[slot].ty else {
                return None;
            };
            if **element != Type::Cell(PACKED_I32) {
                return None;
            }
        }
        let access = self.effects.arrays.entry(slot).or_default();
        access.write |= write;
        access.indirect |= dense_array::word_local(at) != Some(self.index);
        Some(())
    }

    fn statement(&mut self, statement: &S) -> Option<()> {
        match statement {
            S::Initialize { local, value } | S::Assign { local, value }
                if self.effects.locals.contains(local) =>
            {
                self.expression(value)
            }
            S::Block(b) => self.block(b),
            S::If {
                condition,
                then_block,
                else_block,
            } => {
                self.expression(condition)?;
                self.block(then_block)?;
                self.block(else_block)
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
                self.access(*local, at, true)?;
                self.expression(dense_array::fresh_element(value)?)
            }
            S::CellPathUpdate {
                local,
                path,
                value,
                shared: false,
                ..
            } => {
                let [CellProjection::Index(at)] = path.as_slice() else {
                    return None;
                };
                self.access(*local, at, true)?;
                self.expression(value)
            }
            S::CellArrayUpdate {
                local,
                index,
                value,
                shared: false,
                ..
            } => {
                self.access(*local, index, true)?;
                self.expression(value)
            }
            S::Evaluate(value) => self.expression(value),
            _ => None,
        }
    }

    fn expression(&mut self, e: &Expression) -> Option<()> {
        if !plain_scalar(&e.ty) {
            return None;
        }
        match &e.kind {
            E::Integer(_) | E::Boolean(_) => Some(()),
            E::Local(slot) => {
                self.effects.captures.insert(*slot);
                Some(())
            }
            E::CellRead(cell) if let E::Local(slot) = cell.kind => {
                self.effects.captures.insert(slot);
                Some(())
            }
            E::Primitive {
                op:
                    vita_core::ir::PrimitiveOp::Abs
                    | vita_core::ir::PrimitiveOp::Min
                    | vita_core::ir::PrimitiveOp::Max,
                args,
            } => {
                for arg in args {
                    self.expression(arg)?;
                }
                Some(())
            }
            E::CellRead(cell) => {
                let (slot, base, at) = dense_array::direct_read(cell)?;
                if !matches!(base.kind, E::Local(_)) {
                    return None;
                }
                self.access(slot, at, false)
            }
            E::Not(a) | E::CheckedNegate(a) => self.expression(a),
            E::CheckedBinary { left, right, .. }
            | E::BinaryProven { left, right, .. }
            | E::Compare { left, right, .. }
            | E::Logical { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)
            }
            E::BlockValue { block, value } => {
                self.block(block)?;
                self.expression(value)
            }
            E::IfValue {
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
                self.expression(else_value)
            }
            _ => None,
        }
    }
}

pub(super) fn induction<'a>(
    condition: &'a Expression,
    body: &Block,
) -> Option<(usize, &'a Expression)> {
    let E::Compare {
        operation: Binary::Less,
        left,
        right,
    } = &condition.kind
    else {
        return None;
    };
    let index = dense_array::word_local(left)?;
    // Ordinary writes to array elements preserve array length and detach
    // from any captured scalar cell. Write grants are checked at dispatch.
    let invariant = match &right.kind {
        E::Integer(_) => true,
        E::Local(slot) => *slot != index,
        E::CellRead(base) | E::CellArrayLength(base) => matches!(base.kind, E::Local(_)),
        _ => false,
    };
    if body.returns || right.ty != left.ty || !invariant {
        return None;
    }
    let step = body.statements.last()?;
    (super::dense_count::increment(step)? == index).then_some((index, right))
}
