//! Replay a lexical proof that an ordinary array copy is only observed through
//! scalar reads after one indexed write. Keep the source map and the one
//! replacement value instead of detaching every map along the write path.
use super::{
    Binary, Block, Emitter, Expression, ExpressionKind as Expr, PathProjection, Scalar, Statement,
    Type,
};
use vita_core::ir::{CellProjection, Local};

#[derive(Debug, PartialEq, Eq)]
struct CopyProof {
    source: usize,
    copy: usize,
    update: usize,
}

struct Verify<'a> {
    locals: &'a [Local],
    proof: &'a CopyProof,
    copy_live: bool,
    reads_copy: bool,
}

fn scalar_slot(locals: &[Local], slot: usize) -> Option<&Type> {
    let info = locals.get(slot)?;
    match info.ty {
        Type::Cell(scalar) | Type::Scalar(scalar)
            if info.drop.is_none() && !scalar.managed_bytes() =>
        {
            Some(&info.ty)
        }
        _ => None,
    }
}

fn write(
    statement: &Statement,
    copy: usize,
) -> Option<(&[CellProjection], &Expression, Option<Binary>)> {
    match statement {
        Statement::CellPathRebind {
            local,
            path,
            value,
            shared: false,
            dynamic_shape_depth: 0,
            ..
        } if *local == copy => {
            let Expr::CellNew(value) = &value.kind else {
                return None;
            };
            Some((path, value, None))
        }
        Statement::CellPathUpdate {
            local,
            path,
            value,
            compound,
            shared: false,
            ..
        } if *local == copy => Some((path, value, *compound)),
        _ => None,
    }
}

impl CopyProof {
    fn derive(locals: &[Local], block: &Block, statements: &[Statement]) -> Option<Self> {
        let [Statement::Initialize { local: copy, value }, rest @ ..] = statements else {
            return None;
        };
        // CellAccess replaces the source grant. Indexed updates consult the
        // root binding grant, even when the path traverses several arrays.
        let Expr::CellAccess {
            cell,
            shared: false,
        } = &value.kind
        else {
            return None;
        };
        let Expr::Local(source) = cell.kind else {
            return None;
        };
        if *copy == source
            || !block.locals.contains(copy)
            || !matches!(value.ty, Type::CellArray(..))
        {
            return None;
        }
        for slot in [source, *copy] {
            let info = locals.get(slot)?;
            if info.drop.is_some() || info.ty != value.ty || cell.ty != info.ty {
                return None;
            }
        }

        let update = 1 + rest.iter().position(|stmt| write(stmt, *copy).is_some())?;
        let proof = Self {
            source,
            copy: *copy,
            update,
        };
        let mut verify = Verify {
            locals,
            proof: &proof,
            copy_live: false,
            reads_copy: false,
        };
        for statement in &statements[1..update] {
            verify.statement(statement)?;
        }
        let (path, value, _) = write(&statements[update], *copy)?;
        let mut leaf = &locals[*copy].ty;
        for step in path {
            let (CellProjection::Index(index), Type::CellArray(child, _)) = (step, leaf) else {
                return None;
            };
            if index.ty != Type::Scalar(Scalar::Usize) {
                return None;
            }
            verify.scalar(index)?;
            leaf = child;
        }
        if leaf != &Type::Cell(value.ty.scalar()?) {
            return None;
        }
        verify.scalar(value)?;
        verify.copy_live = true;
        for statement in &statements[update + 1..] {
            verify.statement(statement)?;
        }
        verify.reads_copy.then_some(proof)
    }

    fn verify(&self, locals: &[Local], block: &Block, statements: &[Statement]) -> bool {
        Self::derive(locals, block, statements).as_ref() == Some(self)
    }
}

impl Verify<'_> {
    // Straight-line scalar operations can change data in aliased leaves. They
    // leave the source slot, the map structure and its bounds intact.
    fn statement(&mut self, statement: &Statement) -> Option<()> {
        match statement {
            Statement::Initialize { local, value }
            | Statement::Assign { local, value }
            | Statement::CellUpdate { local, value, .. } => {
                scalar_slot(self.locals, *local)?;
                if let Expr::CellNew(payload) = &value.kind {
                    self.scalar(payload)
                } else {
                    self.scalar(value)
                }
            }
            Statement::Evaluate(value) | Statement::Print { value, .. } => self.scalar(value),
            Statement::ReleaseCell(local) => self.release(*local),
            _ => None,
        }
    }

    fn release(&mut self, local: usize) -> Option<()> {
        if local == self.proof.copy {
            if !self.copy_live {
                return None;
            }
            self.copy_live = false;
            Some(())
        } else {
            scalar_slot(self.locals, local).map(|_| ())
        }
    }

    fn scalar(&mut self, expr: &Expression) -> Option<()> {
        let scalar = expr.ty.scalar()?;
        if scalar.managed_bytes() {
            return None;
        }
        match &expr.kind {
            Expr::Integer(_) | Expr::Boolean(_) => Some(()),
            Expr::Local(local) if scalar_slot(self.locals, *local)? == &expr.ty => Some(()),
            Expr::CellRead(cell) if cell.ty == Type::Cell(scalar) => self.place(cell),
            Expr::CheckedNegate(value) | Expr::Not(value) => self.scalar(value),
            Expr::CheckedBinary { left, right, .. }
            | Expr::BinaryProven { left, right, .. }
            | Expr::Compare { left, right, .. } => {
                self.scalar(left)?;
                self.scalar(right)
            }
            Expr::ReleaseCells { value, locals } => {
                self.scalar(value)?;
                for &local in locals {
                    self.release(local)?;
                }
                Some(())
            }
            _ => None,
        }
    }

    fn place(&mut self, cell: &Expression) -> Option<()> {
        let (slot, releases, indices) = place(cell)?;
        if self.locals.get(slot)?.drop.is_some() {
            return None;
        }
        let mut layout = &self.locals[slot].ty;
        for index in &indices {
            let Type::CellArray(child, _) = layout else {
                return None;
            };
            if index.ty != Type::Scalar(Scalar::Usize) {
                return None;
            }
            layout = child;
        }
        if layout != &cell.ty {
            return None;
        }
        if slot == self.proof.copy {
            if !self.copy_live {
                return None;
            }
            self.reads_copy = true;
        }
        for &local in releases {
            self.release(local)?;
        }
        for index in indices {
            self.scalar(index)?;
        }
        Some(())
    }
}

fn place(mut cell: &Expression) -> Option<(usize, &[usize], Vec<&Expression>)> {
    let mut indices = Vec::new();
    while let Expr::CellArrayIndex { array, index } = &cell.kind {
        indices.push(index.as_ref());
        cell = array;
    }
    let (releases, root) = match &cell.kind {
        Expr::ReleaseCells { value, locals } => (locals.as_slice(), value.as_ref()),
        _ => (&[][..], cell),
    };
    let Expr::Local(local) = root.kind else {
        return None;
    };
    indices.reverse();
    Some((local, releases, indices))
}

pub(super) struct Overlay {
    copy: usize,
    source: String,
    offsets: Vec<String>,
    value: String,
}

fn read_leaf(emitter: &mut Emitter<'_, '_>, parent: &str, index: &str, scalar: Scalar) -> String {
    if let Some(width) = emitter.packed_read_width(scalar) {
        emitter.value(format!(
            "call i{width} @__vita_array_read_i{width}(ptr {parent}, i64 {index})"
        ))
    } else {
        let cell = emitter.array_cell(parent, index);
        emitter.read_cell_data(&cell, scalar.bits())
    }
}

pub(super) fn read(
    emitter: &mut Emitter<'_, '_>,
    cell: &Expression,
    scalar: Scalar,
) -> Option<String> {
    let (local, releases, indices) = place(cell)?;
    let overlay = emitter.sparse_copy.as_ref()?;
    if local != overlay.copy {
        return None;
    }
    let copy = overlay.copy;
    let replacement = overlay.value.clone();
    let mut parent = overlay.source.clone();
    let offsets = overlay.offsets.clone();
    let mut equal = String::from("true");
    let last = indices.len() - 1;
    emitter.release_cells(releases.iter().filter(|&&local| local != copy));

    for (depth, (index, offset)) in indices.into_iter().zip(offsets).enumerate() {
        let at = emitter.expression(index).expect("verified copy read index");
        emitter.check_array_index(&parent, &at, index.span);
        let same = emitter.value(format!("icmp eq i64 {at}, {offset}"));
        equal = emitter.value(format!("and i1 {equal}, {same}"));
        if depth == last {
            let fresh = emitter.fresh_label();
            let old = emitter.fresh_label();
            let done = emitter.fresh_label();
            emitter.conditional(&equal, &fresh, &old);
            emitter.label(&fresh);
            emitter.branch(&done);
            emitter.label(&old);
            let base = read_leaf(emitter, &parent, &at, scalar);
            emitter.branch(&done);
            emitter.label(&done);
            return Some(emitter.value(format!(
                "phi i{} [ {replacement}, %{fresh} ], [ {base}, %{old} ]",
                scalar.bits()
            )));
        }
        parent = emitter.array_cell(&parent, &at);
    }
    unreachable!("verified copy read path")
}

pub(super) fn emit(emitter: &mut Emitter<'_, '_>, block: &Block, statements: &[Statement]) -> bool {
    if !emitter.globals.native_proofs || emitter.worker.is_some() || emitter.sparse_copy.is_some() {
        return false;
    }
    let Some(proof) = CopyProof::derive(&emitter.function.locals, block, statements) else {
        return false;
    };
    if emitter.dense_arrays.contains_key(&proof.source)
        || emitter.dense_arrays.contains_key(&proof.copy)
        || !proof.verify(&emitter.function.locals, block, statements)
    {
        return false;
    }
    // Source cleanup and map mutation are excluded by the replay checks,
    // so this pointer remains live through every lowered read.
    let source = emitter.load_cell_handle(proof.source);
    let source = emitter.cell_pointer(&source);
    for statement in &statements[1..proof.update] {
        let depth = emitter.temporaries.len();
        emitter
            .statement(statement)
            .expect("verified copy setup statement");
        emitter.temporaries.truncate(depth);
    }

    let statement = &statements[proof.update];
    let (path, value, compound) = write(statement, proof.copy).expect("verified indexed write");
    let span = match statement {
        Statement::CellPathUpdate { span, .. } | Statement::CellPathRebind { span, .. } => *span,
        _ => unreachable!("verified write kind"),
    };
    let path = path.iter().map(|step| match step {
        CellProjection::Index(index) => PathProjection::Index(index),
        _ => unreachable!("verified array projection"),
    });
    let projected = emitter
        .path_coordinates(&source, path, false)
        .expect("verified write path");
    let scalar = value.ty.scalar().expect("verified write type");
    let left = compound.map(|_| {
        read_leaf(
            emitter,
            &projected.parent,
            projected.offsets.last().unwrap(),
            scalar,
        )
    });
    let right = emitter.expression(value).expect("verified write value");
    let value = match (compound, left) {
        (Some(operation), Some(left)) => emitter.arithmetic(operation, &left, &right, scalar, span),
        _ => right,
    };
    emitter.sparse_copy = Some(Overlay {
        copy: proof.copy,
        source,
        offsets: projected.offsets,
        value,
    });
    for statement in &statements[proof.update + 1..] {
        let depth = emitter.temporaries.len();
        emitter
            .statement(statement)
            .expect("verified copy consumer");
        emitter.temporaries.truncate(depth);
    }
    emitter.sparse_copy = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::diagnostic::Span;

    const SPAN: Span = Span { line: 1, column: 1 };
    const WORD: Type = Type::Scalar(Scalar::Usize);
    const CELL: Type = Type::Cell(Scalar::Usize);

    fn expression(ty: Type, kind: Expr) -> Expression {
        Expression {
            ty,
            kind,
            span: SPAN,
        }
    }

    fn local(ty: Type) -> Local {
        Local {
            name: String::new(),
            ty,
            mutable: true,
            drop: None,
        }
    }

    #[test]
    fn replay_rejects_forged_sources_writes_and_escapes() {
        let array = Type::CellArray(Box::new(CELL), None);
        let locals = [
            local(array.clone()),
            local(array.clone()),
            local(array.clone()),
        ];
        let source = expression(array.clone(), Expr::Local(0));
        let copy = expression(array.clone(), Expr::Local(1));
        let index = expression(WORD, Expr::Integer(0));
        let new = expression(WORD, Expr::Integer(9));
        let block = Block {
            locals: vec![1],
            returns: false,
            statements: vec![
                Statement::Initialize {
                    local: 1,
                    value: expression(
                        array.clone(),
                        Expr::CellAccess {
                            cell: Box::new(source),
                            shared: false,
                        },
                    ),
                },
                Statement::CellPathRebind {
                    local: 1,
                    path: vec![CellProjection::Index(Box::new(index.clone()))],
                    value: expression(CELL, Expr::CellNew(Box::new(new))),
                    dynamic_shape_depth: 0,
                    shared: false,
                    span: SPAN,
                },
                Statement::Evaluate(expression(
                    WORD,
                    Expr::CellRead(Box::new(expression(
                        CELL,
                        Expr::CellArrayIndex {
                            array: Box::new(copy.clone()),
                            index: Box::new(index),
                        },
                    ))),
                )),
            ],
        };

        let proof = CopyProof::derive(&locals, &block, &block.statements).unwrap();
        let forged = CopyProof { source: 2, ..proof };
        assert!(!forged.verify(&locals, &block, &block.statements));
        let forged = CopyProof { update: 2, ..proof };
        assert!(!forged.verify(&locals, &block, &block.statements));

        let mut shared = block.clone();
        let Statement::CellPathRebind { shared: grant, .. } = &mut shared.statements[1] else {
            unreachable!()
        };
        *grant = true;
        assert!(!proof.verify(&locals, &shared, &shared.statements));

        let mut escape = block.clone();
        escape.statements.push(Statement::Initialize {
            local: 2,
            value: copy,
        });
        assert!(!proof.verify(&locals, &escape, &escape.statements));

        let mut released = block.clone();
        released.statements.insert(2, Statement::ReleaseCell(0));
        assert!(!proof.verify(&locals, &released, &released.statements));

        let mut second_write = block.clone();
        second_write
            .statements
            .insert(2, block.statements[1].clone());
        assert!(!proof.verify(&locals, &second_write, &second_write.statements));

        let mut called = block.clone();
        called.statements.insert(
            2,
            Statement::Evaluate(expression(
                WORD,
                Expr::Call {
                    function: 0,
                    arguments: vec![],
                },
            )),
        );
        assert!(!proof.verify(&locals, &called, &called.statements));
    }
}
