//! Cache borrowed array paths during straight-line scalar lowering.
//! Cache entries are created only after a checked traversal succeeds. The
//! statement whitelist keeps the root and all child maps alive and stable.
use super::{
    Binary, Emitter, Expression, ExpressionKind as Expr, PathProjection, Span, Statement, Type,
    packed_width,
};
use vita_core::ir::Scalar;

#[derive(Default)]
pub(super) struct Cache {
    enabled: bool,
    cells: Vec<(usize, Vec<Index>, String)>,
}

#[derive(Clone, PartialEq, Eq)]
enum Index {
    Constant(i128),
    Frame(usize),
    Binary(Binary, Box<Self>, Box<Self>),
}

impl Index {
    fn verify(expression: &Expression) -> Option<Self> {
        if expression.ty != Type::Scalar(Scalar::Usize) {
            return None;
        }
        match &expression.kind {
            Expr::Integer(value) => Some(Self::Constant(*value)),
            Expr::Local(local) => Some(Self::Frame(*local)),
            Expr::CheckedBinary {
                operation,
                left,
                right,
            }
            | Expr::BinaryProven {
                operation,
                left,
                right,
            } => Some(Self::Binary(
                *operation,
                Box::new(Self::verify(left)?),
                Box::new(Self::verify(right)?),
            )),
            _ => None,
        }
    }

    fn uses(&self, local: usize) -> bool {
        match self {
            Self::Constant(_) => false,
            Self::Frame(slot) => *slot == local,
            Self::Binary(_, left, right) => left.uses(local) || right.uses(local),
        }
    }
}

fn scalar_operand(expression: &Expression) -> bool {
    match &expression.kind {
        Expr::Integer(_) | Expr::Boolean(_) | Expr::Local(_) => true,
        Expr::CellRead(cell) => scalar_location(cell),
        Expr::CheckedBinary { left, right, .. } | Expr::BinaryProven { left, right, .. } => {
            scalar_operand(left) && scalar_operand(right)
        }
        _ => false,
    }
}

fn scalar_location(expression: &Expression) -> bool {
    match &expression.kind {
        Expr::Local(_) => true,
        Expr::CellArrayIndex { array, index } => {
            Index::verify(index).is_some() && scalar_location(array)
        }
        _ => false,
    }
}

impl Cache {
    pub(super) fn reset(&mut self) {
        self.enabled = false;
        self.cells.clear();
    }

    pub(super) fn begin(&mut self, statement: &Statement) {
        self.enabled = match statement {
            Statement::Initialize { value, .. } | Statement::Assign { value, .. } => {
                matches!(value.ty, Type::Scalar(scalar) if !scalar.managed_bytes())
                    && scalar_operand(value)
            }
            Statement::CellPathUpdate {
                path,
                shared: true,
                value,
                ..
            } => {
                use vita_core::ir::CellProjection;
                path.len() >= 2
                    && path.iter().all(|projection| {
                        matches!(projection, CellProjection::Index(index) if Index::verify(index).is_some())
                    })
                    && matches!(value.ty, Type::Scalar(scalar) if !scalar.managed_bytes())
                    && scalar_operand(value)
            }
            _ => false,
        };
        if !self.enabled {
            self.cells.clear();
        }
    }

    pub(super) fn end(&mut self, statement: &Statement) {
        self.enabled = false;
        if let Statement::Initialize { local, .. } | Statement::Assign { local, .. } = statement {
            self.cells
                .retain(|(_, indices, _)| !indices.iter().any(|index| index.uses(*local)));
        }
    }
}

impl Emitter<'_, '_> {
    fn load_path_cell(&mut self, local: usize, indices: &[&Expression]) -> Option<String> {
        if !self.path_reuse.enabled
            || !matches!(self.function.locals[local].ty, Type::CellArray(..))
        {
            return None;
        }
        let key = indices
            .iter()
            .map(|index| Index::verify(index))
            .collect::<Option<Vec<_>>>()?;
        let (prefix, mut parent) = (1..=indices.len())
            .rev()
            .find_map(|length| {
                self.path_reuse
                    .cells
                    .iter()
                    .find(|(slot, previous, _)| *slot == local && previous == &key[..length])
                    .map(|(_, _, pointer)| (length, pointer.clone()))
            })
            .unwrap_or_else(|| {
                let root = self.load_cell_handle(local);
                (0, self.cell_pointer(&root))
            });
        if prefix != 0 {
            self.line("; nested array parent reuse");
        }
        for (position, index) in indices.iter().enumerate().skip(prefix) {
            let offset = self
                .expression(index)
                .expect("verified straight-line index");
            self.check_array_index(&parent, &offset, index.span);
            parent = self.indexed_cell(&parent, &offset);
            self.path_reuse
                .cells
                .push((local, key[..=position].to_vec(), parent.clone()));
        }
        Some(parent)
    }

    pub(super) fn write_reused_boxed_path(
        &mut self,
        local: usize,
        steps: &[PathProjection<'_>],
        value: &Expression,
        compound: Option<Binary>,
        span: Span,
    ) -> Option<()> {
        let scalar = value.ty.scalar()?;
        if scalar.managed_bytes() || packed_width(scalar).is_some() {
            return None;
        }
        // The checked array slot already owns a scalar cell. Selecting it
        // before the RHS requires no packed storage materialization.
        let indices = self.write_indices(steps)?;
        let cell = self.load_path_cell(local, &indices)?;
        let bits = scalar.bits();
        let left = compound.map(|_| self.read_cell_data(&cell, bits));
        let right = self
            .expression(value)
            .expect("verified straight-line value");
        let result = match (compound, left) {
            (Some(operation), Some(left)) => {
                self.arithmetic(operation, &left, &right, scalar, span)
            }
            _ => right,
        };
        let data = self.widen_cell_data(result, bits);
        self.write_cell_data(&cell, &data);
        Some(())
    }

    fn write_indices<'a>(&self, steps: &[PathProjection<'a>]) -> Option<Vec<&'a Expression>> {
        if !self.path_reuse.enabled || steps.len() < 2 {
            return None;
        }
        steps
            .iter()
            .map(|step| match step {
                PathProjection::Index(index) => Some(*index),
                PathProjection::Field(_) => None,
            })
            .collect()
    }

    pub(super) fn reused_write_coordinates(
        &mut self,
        local: usize,
        steps: &[PathProjection<'_>],
    ) -> Option<(String, String)> {
        let indices = self.write_indices(steps)?;
        let (last, prefix) = indices.split_last()?;
        Index::verify(last)?;
        self.reused_coordinates(local, prefix, last)
    }

    fn reused_coordinates(
        &mut self,
        local: usize,
        indices: &[&Expression],
        last: &Expression,
    ) -> Option<(String, String)> {
        let parent = self.load_path_cell(local, indices)?;
        let offset = self.expression(last).expect("verified straight-line index");
        self.check_array_index(&parent, &offset, last.span);
        Some((parent, offset))
    }

    pub(super) fn reused_path_read(&mut self, cell: &Expression, scalar: Scalar) -> Option<String> {
        if !self.path_reuse.enabled || scalar.managed_bytes() {
            return None;
        }
        let Expr::CellArrayIndex { array, index } = &cell.kind else {
            return None;
        };
        Index::verify(index)?;
        let mut base = array.as_ref();
        let mut indices = Vec::new();
        while let Expr::CellArrayIndex { array, index } = &base.kind {
            indices.push(index.as_ref());
            base = array;
        }
        let Expr::Local(local) = base.kind else {
            return None;
        };
        if indices.is_empty() {
            return None;
        }
        indices.reverse();
        if packed_width(scalar).is_none() {
            indices.push(index);
            let cell = self.load_path_cell(local, &indices)?;
            return Some(self.read_cell_data(&cell, scalar.bits()));
        }
        let (parent, offset) = self.reused_coordinates(local, &indices, index)?;
        if let Some(width) = self.packed_read_width(scalar) {
            return Some(self.value(format!(
                "call i{width} @__vita_array_read_i{width}(ptr {parent}, i64 {offset})"
            )));
        }
        let cell = self.indexed_cell(&parent, &offset);
        Some(self.read_cell_data(&cell, scalar.bits()))
    }
}
