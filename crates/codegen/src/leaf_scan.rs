//! Verified scans resolve a read or unique write leaf once per chunk.

use super::{
    Binary, Block, CellProjection, Emitter, Expression, ExpressionKind as Expr, Scalar, Statement,
    Type, dense_array::word_local, dense_count::increment,
};
use std::collections::{BTreeMap, BTreeSet};
use vita_core::ir::Local;

#[derive(Debug, PartialEq, Eq)]
struct Scan {
    index: usize,
    bound: Bound,
    arrays: BTreeSet<usize>,
    write: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Local(usize),
    Literal(i128),
}

impl Scan {
    fn derive(locals: &[Local], condition: &Expression, body: &Block) -> Option<Self> {
        let Expr::Compare {
            operation: Binary::Less,
            left,
            right,
        } = &condition.kind
        else {
            return None;
        };
        if condition.ty != Type::Scalar(Scalar::Bool) || body.returns || !body.locals.is_empty() {
            return None;
        }
        let index = word_local(left)?;
        if local_scalar(locals, index)? != Scalar::Usize {
            return None;
        }
        let bound = match right.kind {
            Expr::Local(local)
                if local != index
                    && word_local(right) == Some(local)
                    && local_scalar(locals, local) == Some(Scalar::Usize) =>
            {
                Bound::Local(local)
            }
            Expr::Integer(value)
                if right.ty == Type::Scalar(Scalar::Usize) && Scalar::Usize.fits(value) =>
            {
                Bound::Literal(value)
            }
            _ => return None,
        };
        let (step, updates) = body.statements.split_last()?;
        if increment(step)? != index {
            return None;
        }

        let mut scan = Self {
            index,
            bound,
            arrays: BTreeSet::new(),
            write: None,
        };
        if let Some(writer) = Self::write_scan(locals, index, scan.bound, updates) {
            return Some(writer);
        }
        for update in updates {
            let Statement::Assign { local, value } = update else {
                return None;
            };
            if *local == index
                || scan.bound == Bound::Local(*local)
                || local_scalar(locals, *local)? != value.ty.scalar()?
            {
                return None;
            }
            scan.expression(locals, value)?;
        }
        (!scan.arrays.is_empty()).then_some(scan)
    }

    fn write_scan(
        locals: &[Local],
        index: usize,
        bound: Bound,
        updates: &[Statement],
    ) -> Option<Self> {
        let [store] = updates else {
            return None;
        };
        let (target, at, value) = plain_store(store)?;
        let info = locals.get(target)?;
        let Type::CellArray(element, _) = &info.ty else {
            return None;
        };
        if word_local(at) != Some(index)
            || info.drop.is_some()
            || **element != Type::Cell(value.ty.scalar()?)
        {
            return None;
        }
        let mut scan = Self {
            index,
            bound,
            arrays: BTreeSet::new(),
            write: Some(target),
        };
        scan.expression(locals, value)?;
        // No alias reads or reference creation can observe this leaf
        // between stores. Scalar expressions can still fail normally.
        if !scan.arrays.is_empty() {
            return None;
        }
        scan.arrays.insert(target);
        Some(scan)
    }

    fn verify(&self, locals: &[Local], condition: &Expression, body: &Block) -> bool {
        Self::derive(locals, condition, body).as_ref() == Some(self)
    }

    // Only plain scalar expressions and direct indexed value reads are legal.
    // Calls, reference escape, ownership cleanup, or mutation could invalidate
    // a leaf cursor or make a hoisted bounds decision observable.
    fn expression(&mut self, locals: &[Local], expression: &Expression) -> Option<()> {
        let scalar = expression.ty.scalar()?;
        if scalar.managed_bytes() {
            return None;
        }
        match &expression.kind {
            Expr::Integer(_) | Expr::Boolean(_) => Some(()),
            Expr::Local(local) if local_scalar(locals, *local) == Some(scalar) => Some(()),
            Expr::CheckedNegate(value) | Expr::Not(value) => self.expression(locals, value),
            Expr::CheckedBinary { left, right, .. }
            | Expr::BinaryProven { left, right, .. }
            | Expr::Compare { left, right, .. }
            | Expr::Logical { left, right, .. } => {
                self.expression(locals, left)?;
                self.expression(locals, right)
            }
            Expr::CellRead(cell) => {
                let Expr::CellArrayIndex { array, index } = &cell.kind else {
                    return None;
                };
                let Expr::Local(local) = array.kind else {
                    return None;
                };
                let info = locals.get(local)?;
                let Type::CellArray(element, _) = &info.ty else {
                    return None;
                };
                if info.drop.is_some()
                    || info.ty != array.ty
                    || cell.ty != Type::Cell(scalar)
                    || **element != cell.ty
                    || word_local(index) != Some(self.index)
                {
                    return None;
                }
                self.arrays.insert(local);
                Some(())
            }
            _ => None,
        }
    }
}

pub(super) fn plain_store(statement: &Statement) -> Option<(usize, &Expression, &Expression)> {
    match statement {
        Statement::CellPathRebind {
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
            let Expr::CellNew(payload) = &value.kind else {
                return None;
            };
            let Type::Cell(scalar) = value.ty else {
                return None;
            };
            (payload.ty == Type::Scalar(scalar) && !scalar.managed_bytes())
                .then_some((*local, at, payload))
        }
        _ => None,
    }
}

fn local_scalar(locals: &[Local], local: usize) -> Option<Scalar> {
    let info = locals.get(local)?;
    if info.drop.is_some() {
        return None;
    }
    info.ty.scalar()
}

pub(super) struct Leaf {
    node: String,
    start: String,
    contiguous: Option<String>,
}

pub(super) fn emit(
    emitter: &mut Emitter<'_, '_>,
    condition: &Expression,
    body: &Block,
) -> Option<String> {
    if !emitter.globals.native_proofs || emitter.worker.is_some() {
        return None;
    }
    let locals = &emitter.function.locals;
    let scan = Scan::derive(locals, condition, body)?;
    if !scan.verify(locals, condition, body)
        || scan
            .arrays
            .iter()
            .any(|local| emitter.dense_arrays.contains_key(local))
    {
        return None;
    }

    let start = emitter.value(format!("load i64, ptr %slot.{}", scan.index));
    let end = match scan.bound {
        Bound::Local(local) => emitter.value(format!("load i64, ptr %slot.{local}")),
        Bound::Literal(value) => value.to_string(),
    };
    Some(emit_scan(
        emitter,
        scan,
        &start,
        &end,
        &body.statements[..body.statements.len() - 1],
    ))
}

fn emit_scan(
    emitter: &mut Emitter<'_, '_>,
    scan: Scan,
    start: &str,
    end: &str,
    statements: &[Statement],
) -> String {
    let checked = emitter.fresh_label();
    let joined = emitter.fresh_label();
    let guard = emitter.fresh_label();
    let chunk = emitter.fresh_label();
    let values = emitter.fresh_label();
    let next_chunk = emitter.fresh_label();

    emitter.line(if scan.write.is_some() {
        "; array leaf write scan/v1"
    } else {
        "; array leaf scan/v1"
    });
    let active = emitter.value(format!("icmp ult i64 {start}, {end}"));
    emitter.conditional(&active, &guard, &joined);
    emitter.label(&guard);
    let mut maps = BTreeMap::new();
    for array in scan.arrays {
        let handle = emitter.value(format!("load {{ptr,i1}}, ptr %slot.{array}"));
        if scan.write == Some(array) {
            let granted = emitter.value(format!("extractvalue {{ptr,i1}} {handle}, 1"));
            let ordinary = emitter.fresh_label();
            emitter.conditional(&granted, &checked, &ordinary);
            emitter.label(&ordinary);
        }
        let map = emitter.cell_pointer(&handle);
        let exists = emitter.value(format!("icmp ne ptr {map}, null"));
        let check_length = emitter.fresh_label();
        emitter.conditional(&exists, &check_length, &checked);
        emitter.label(&check_length);
        let length = emitter.value(format!("call i64 @__vita_array_length(ptr {map})"));
        let contained = emitter.value(format!("icmp ule i64 {end}, {length}"));
        let next = emitter.fresh_label();
        emitter.conditional(&contained, &next, &checked);
        emitter.label(&next);
        maps.insert(array, map);
    }
    emitter.branch(&chunk);
    emitter.label(&chunk);

    let index = emitter.value(format!("load i64, ptr %slot.{}", scan.index));
    let mut limit = end.to_owned();
    for (array, map) in maps {
        let writing = scan.write == Some(array);
        let query = if writing {
            "find_unique_leaf"
        } else {
            "find_leaf"
        };
        let leaf = emitter.value(format!(
            "call {{ptr,i64}} @__vita_array_{query}(ptr {map}, i64 {index})"
        ));
        let node = emitter.value(format!("extractvalue {{ptr,i64}} {leaf}, 0"));
        if writing {
            let unique = emitter.value(format!("icmp ne ptr {node}, null"));
            let owned = emitter.fresh_label();
            emitter.conditional(&unique, &owned, &checked);
            emitter.label(&owned);
        }
        let at = emitter.value(format!("extractvalue {{ptr,i64}} {leaf}, 1"));
        let start = emitter.value(format!("sub i64 {index}, {at}"));
        let length = emitter.value(format!("call i64 @__vita_node_length(ptr {node})"));
        let stop = emitter.value(format!("add i64 {start}, {length}"));
        let shorter = emitter.value(format!("icmp ult i64 {stop}, {limit}"));
        limit = emitter.value(format!("select i1 {shorter}, i64 {stop}, i64 {limit}"));
        let Type::CellArray(element, _) = &emitter.function.locals[array].ty else {
            unreachable!("verified array scan")
        };
        let contiguous = if !writing
            && matches!(**element, Type::Cell(scalar) if emitter.packed_read_width(scalar).is_some())
        {
            Some(emitter.value(format!(
                "call ptr @__vita_leaf_contiguous_slots(ptr {node})"
            )))
        } else {
            None
        };
        emitter.scan_leaves.insert(
            array,
            Leaf {
                node,
                start,
                contiguous,
            },
        );
    }
    if let Some(target) = scan.write {
        let node = emitter.scan_leaves[&target].node.clone();
        let backing = emitter.value(format!("call ptr @__vita_node_right(ptr {node})"));
        emitter.branch(&values);
        emitter.label(&values);
        emit_store(emitter, target, &backing, &statements[0]);
        next_value(emitter, scan.index, &limit, &values, &next_chunk);
    } else {
        let contiguous: Vec<_> = emitter
            .scan_leaves
            .values()
            .filter_map(|leaf| leaf.contiguous.clone())
            .collect();
        if contiguous.is_empty() {
            emitter.branch(&values);
        } else {
            let direct = emitter.fresh_label();
            let mut eligible = "true".to_owned();
            for slots in contiguous {
                let valid = emitter.value(format!("icmp ne ptr {slots}, null"));
                eligible = emitter.value(format!("and i1 {eligible}, {valid}"));
            }
            emitter.conditional(&eligible, &direct, &values);
            emitter.label(&direct);
            emit_read_updates(emitter, statements);
            next_value(emitter, scan.index, &limit, &direct, &next_chunk);
            for leaf in emitter.scan_leaves.values_mut() {
                leaf.contiguous = None;
            }
        }
        emitter.label(&values);
        emit_read_updates(emitter, statements);
        next_value(emitter, scan.index, &limit, &values, &next_chunk);
    }
    emitter.scan_leaves.clear();
    emitter.label(&next_chunk);
    let index = emitter.value(format!("load i64, ptr %slot.{}", scan.index));
    let more = emitter.value(format!("icmp ult i64 {index}, {end}"));
    emitter.conditional(&more, &chunk, &joined);
    emitter.label(&checked);
    joined
}

fn emit_read_updates(emitter: &mut Emitter<'_, '_>, statements: &[Statement]) {
    // Preserve evaluation, accumulator updates, and checked arithmetic.
    for statement in statements {
        emitter
            .statement(statement)
            .expect("verified scalar update");
    }
}

fn emit_store(emitter: &mut Emitter<'_, '_>, target: usize, backing: &str, statement: &Statement) {
    let (_, at, payload) = plain_store(statement).expect("verified fresh store");
    let Leaf { node, start, .. } = &emitter.scan_leaves[&target];
    let (node, start) = (node.clone(), start.clone());
    let index = emitter.expression(at).expect("verified induction local");
    let relative = emitter.value(format!("sub i64 {index}, {start}"));
    let value = emitter
        .expression(payload)
        .expect("verified scalar expression");
    let bits = payload.ty.scalar().unwrap().bits();
    let data = emitter.widen_cell_data(value, bits);
    let cell = emitter.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 false)"));
    let slot = emitter.value(format!(
        "call ptr @__vita_leaf_detached_slot(ptr {node}, ptr {backing}, i64 {relative})"
    ));
    let previous = emitter.value(format!("load ptr, ptr {slot}"));
    emitter.line(format!("call void @__vita_cell_release(ptr {previous})"));
    emitter.line(format!("store ptr {cell}, ptr {slot}"));
}

fn next_value(
    emitter: &mut Emitter<'_, '_>,
    index: usize,
    limit: &str,
    values: &str,
    next_chunk: &str,
) {
    let current = emitter.value(format!("load i64, ptr %slot.{index}"));
    // The loop enters only with current < limit <= end.
    let next = emitter.value(format!("add nuw i64 {current}, 1"));
    emitter.line(format!("store i64 {next}, ptr %slot.{index}"));
    let same_leaf = emitter.value(format!("icmp ult i64 {next}, {limit}"));
    emitter.conditional(&same_leaf, values, next_chunk);
}

impl Emitter<'_, '_> {
    pub(super) fn scan_load(&mut self, cell: &Expression, scalar: Scalar) -> Option<String> {
        let Expr::CellArrayIndex { array, index } = &cell.kind else {
            return None;
        };
        let Expr::Local(local) = array.kind else {
            return None;
        };
        let Leaf {
            node,
            start,
            contiguous,
        } = self.scan_leaves.get(&local)?;
        let (node, start, contiguous) = (node.clone(), start.clone(), contiguous.clone());
        let index = self.expression(index).expect("verified induction local");
        let relative = self.value(format!("sub i64 {index}, {start}"));
        if let Some(contiguous) = contiguous {
            let slot = self.value(format!(
                "getelementptr inbounds {{ptr, i1}}, ptr {contiguous}, i64 {relative}"
            ));
            let cell = self.value(format!("load ptr, ptr {slot}"));
            return Some(self.read_cell_data(&cell, scalar.bits()));
        }
        if let Some(width) = self.packed_read_width(scalar) {
            return Some(self.value(format!(
                "call i{width} @__vita_leaf_read_i{width}(ptr {node}, i64 {relative})"
            )));
        }
        let slot = self.value(format!(
            "call ptr @__vita_chunk_at(ptr {node}, i64 {relative})"
        ));
        let cell = self.value(format!("load ptr, ptr {slot}"));
        Some(self.read_cell_data(&cell, scalar.bits()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::diagnostic::Span;

    const WORD: Type = Type::Scalar(Scalar::Usize);

    fn expression(ty: Type, kind: Expr) -> Expression {
        Expression {
            ty,
            kind,
            span: Span { line: 1, column: 1 },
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
    fn replay_rejects_forged_sources_and_loop_effects() {
        let cell = Type::Cell(Scalar::Usize);
        let array = Type::CellArray(Box::new(cell.clone()), None);
        let locals = [local(WORD), local(WORD), local(WORD), local(array.clone())];
        let index = || expression(WORD, Expr::Local(0));
        let condition = expression(
            Type::Scalar(Scalar::Bool),
            Expr::Compare {
                operation: Binary::Less,
                left: Box::new(index()),
                right: Box::new(expression(WORD, Expr::Local(1))),
            },
        );
        let mut body = Block {
            statements: vec![
                Statement::Assign {
                    local: 2,
                    value: expression(
                        WORD,
                        Expr::CellRead(Box::new(expression(
                            cell,
                            Expr::CellArrayIndex {
                                array: Box::new(expression(array, Expr::Local(3))),
                                index: Box::new(index()),
                            },
                        ))),
                    ),
                },
                Statement::Assign {
                    local: 0,
                    value: expression(
                        WORD,
                        Expr::CheckedBinary {
                            operation: Binary::Add,
                            left: Box::new(index()),
                            right: Box::new(expression(WORD, Expr::Integer(1))),
                        },
                    ),
                },
            ],
            locals: vec![],
            returns: false,
        };
        let proof = Scan::derive(&locals, &condition, &body).unwrap();
        assert!(proof.verify(&locals, &condition, &body));
        let mut forged = Scan::derive(&locals, &condition, &body).unwrap();
        forged.write = Some(3);
        assert!(!forged.verify(&locals, &condition, &body));
        forged.write = None;
        forged.arrays.clear();
        assert!(!forged.verify(&locals, &condition, &body));
        forged.arrays = proof.arrays.clone();
        forged.bound = Bound::Literal(2);
        assert!(!forged.verify(&locals, &condition, &body));
        let mut rebound = body.clone();
        if let Statement::Assign { local, .. } = &mut rebound.statements[0] {
            *local = 1;
        }
        assert!(!proof.verify(&locals, &condition, &rebound));
        let mut releases = body.clone();
        releases.statements.insert(0, Statement::ReleaseCell(3));
        assert!(!proof.verify(&locals, &condition, &releases));
        if let Statement::Assign { value, .. } = &mut body.statements[0]
            && let Expr::CellRead(cell) = &mut value.kind
            && let Expr::CellArrayIndex { index, .. } = &mut cell.kind
        {
            **index = expression(WORD, Expr::Integer(0));
        } else {
            unreachable!();
        }
        assert!(!proof.verify(&locals, &condition, &body));
    }
}
