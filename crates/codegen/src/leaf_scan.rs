//! Verified scans resolve a read or unique write leaf once per chunk.

use super::{
    Binary, Block, CellProjection, Emitter, Expression, ExpressionKind as Expr, Scalar, Span,
    Statement, Type, dense_array::word_local, dense_count::increment,
};
use std::collections::{BTreeMap, BTreeSet};
use vita_core::ir::Local;

#[derive(Debug, PartialEq, Eq)]
struct Scan {
    index: usize,
    bound: LoopBound,
    arrays: BTreeMap<ArrayPath, Scalar>,
    write: Option<Write>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Write {
    local: usize,
    compound: Option<Binary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bound {
    Local(usize),
    Literal(i128),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopBound {
    Operand(Bound),
    Length(usize),
}

impl LoopBound {
    fn derive(locals: &[Local], right: &Expression) -> Option<Self> {
        if let Expr::CellArrayLength(array) = &right.kind {
            let Expr::Local(root) = array.kind else {
                return None;
            };
            let local = locals.get(root)?;
            return (right.ty == Type::Scalar(Scalar::Usize)
                && matches!(array.ty, Type::CellArray(..))
                && array.ty == local.ty
                && local.drop.is_none())
            .then_some(Self::Length(root));
        }
        operand(locals, right).map(Self::Operand)
    }

    fn uses_word(self, local: usize) -> bool {
        self == Self::Operand(Bound::Local(local))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ArrayPath {
    root: usize,
    prefix: Vec<Bound>,
}

impl ArrayPath {
    fn root(root: usize) -> Self {
        Self {
            root,
            prefix: vec![],
        }
    }

    fn derive(locals: &[Local], mut array: &Expression) -> Option<Self> {
        let mut prefix = Vec::new();
        while let Expr::CellArrayIndex {
            array: parent,
            index,
        } = &array.kind
        {
            let Type::CellArray(element, _) = &parent.ty else {
                return None;
            };
            if **element != array.ty || !matches!(array.ty, Type::CellArray(..)) {
                return None;
            }
            prefix.push(operand(locals, index)?);
            array = parent;
        }
        let Expr::Local(root) = array.kind else {
            return None;
        };
        let info = locals.get(root)?;
        if info.ty != array.ty || info.drop.is_some() {
            return None;
        }
        prefix.reverse();
        Some(Self { root, prefix })
    }
}

fn operand(locals: &[Local], expression: &Expression) -> Option<Bound> {
    if let Some(local) = word_local(expression)
        && local_scalar(locals, local) == Some(Scalar::Usize)
    {
        Some(Bound::Local(local))
    } else if let Expr::Integer(value) = expression.kind
        && expression.ty == Type::Scalar(Scalar::Usize)
        && Scalar::Usize.fits(value)
    {
        Some(Bound::Literal(value))
    } else {
        None
    }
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
        let bound = LoopBound::derive(locals, right)?;
        if bound.uses_word(index) {
            return None;
        }
        let (step, updates) = body.statements.split_last()?;
        if increment(step)? != index {
            return None;
        }

        let mut scan = Self {
            index,
            bound,
            arrays: BTreeMap::new(),
            write: None,
        };
        if let Some(writer) = Self::write_scan(locals, index, scan.bound, updates) {
            return Some(writer);
        }
        let mut changed = BTreeSet::from([index]);
        for update in updates {
            let Statement::Assign { local, value } = update else {
                return None;
            };
            if *local == index
                || scan.bound.uses_word(*local)
                || local_scalar(locals, *local)? != value.ty.scalar()?
            {
                return None;
            }
            changed.insert(*local);
            scan.expression(locals, value)?;
        }
        if scan.arrays.keys().any(|path| {
            path.prefix
                .iter()
                .any(|part| matches!(part, Bound::Local(local) if changed.contains(local)))
        }) {
            return None;
        }
        (!scan.arrays.is_empty()).then_some(scan)
    }

    fn write_scan(
        locals: &[Local],
        index: usize,
        bound: LoopBound,
        updates: &[Statement],
    ) -> Option<Self> {
        let [store] = updates else {
            return None;
        };
        let Store {
            local: target,
            index: at,
            value,
            compound,
            ..
        } = scan_store(store)?;
        let scalar = value.ty.scalar()?;
        let info = locals.get(target)?;
        let Type::CellArray(element, _) = &info.ty else {
            return None;
        };
        if word_local(at) != Some(index)
            || info.drop.is_some()
            || **element != Type::Cell(scalar)
            || compound.is_some() && super::packed_width(scalar).is_none()
        {
            return None;
        }
        let mut scan = Self {
            index,
            bound,
            arrays: BTreeMap::new(),
            write: Some(Write {
                local: target,
                compound,
            }),
        };
        scan.expression(locals, value)?;
        // No alias reads or reference creation can observe this leaf
        // between stores. Scalar expressions can still fail normally.
        if !scan.arrays.is_empty() {
            return None;
        }
        scan.arrays.insert(ArrayPath::root(target), scalar);
        Some(scan)
    }

    fn verify(&self, locals: &[Local], condition: &Expression, body: &Block) -> bool {
        Self::derive(locals, condition, body).as_ref() == Some(self)
    }

    // Only plain scalar expressions and indexed value reads are legal.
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
            Expr::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } if [then_block, else_block].into_iter().all(|block| {
                !block.returns && block.statements.is_empty() && block.locals.is_empty()
            }) =>
            {
                self.expression(locals, condition)?;
                self.expression(locals, then_value)?;
                self.expression(locals, else_value)
            }
            Expr::CellRead(cell) => {
                let Expr::CellArrayIndex { array, index } = &cell.kind else {
                    return None;
                };
                let Type::CellArray(element, _) = &array.ty else {
                    return None;
                };
                if cell.ty != Type::Cell(scalar)
                    || **element != cell.ty
                    || word_local(index) != Some(self.index)
                {
                    return None;
                }
                self.arrays
                    .insert(ArrayPath::derive(locals, array)?, scalar);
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

struct Store<'a> {
    local: usize,
    index: &'a Expression,
    value: &'a Expression,
    compound: Option<Binary>,
    span: Span,
}

fn scan_store(statement: &Statement) -> Option<Store<'_>> {
    let (local, at, value, operation, span) = match statement {
        Statement::CellArrayUpdate {
            local,
            index,
            value,
            compound: Some(operation),
            shared: false,
            span,
        } => (*local, index, value, *operation, *span),
        Statement::CellPathUpdate {
            local,
            path,
            value,
            compound: Some(operation),
            shared: false,
            span,
        } => {
            let [CellProjection::Index(at)] = path.as_slice() else {
                return None;
            };
            (*local, at.as_ref(), value, *operation, *span)
        }
        Statement::CellPathRebind { span, .. } => {
            let (local, at, value) = plain_store(statement)?;
            return Some(Store {
                local,
                index: at,
                value,
                compound: None,
                span: *span,
            });
        }
        _ => return None,
    };
    Some(Store {
        local,
        index: at,
        value,
        compound: Some(operation),
        span,
    })
}

fn local_scalar(locals: &[Local], local: usize) -> Option<Scalar> {
    let info = locals.get(local)?;
    if info.drop.is_some() {
        return None;
    }
    info.ty.scalar()
}

pub(super) struct Leaf {
    index: usize,
    node: String,
    start: String,
    contiguous: Option<String>,
    raw: Option<RawSpan>,
}

#[derive(Clone)]
struct RawSpan {
    pointer: String,
    stride: String,
    start: String,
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
        || scan.write.is_some_and(|write| write.compound.is_some())
            && !emitter.globals.extended_packed
        || scan
            .arrays
            .keys()
            .any(|path| emitter.dense_arrays.contains_key(&path.root))
    {
        return None;
    }

    let start = emitter.value(format!("load i64, ptr %slot.{}", scan.index));
    let Expr::Compare { right, .. } = &condition.kind else {
        unreachable!()
    };
    // Evaluate the initial limit just as the source condition does. The body
    // proof excludes shape changes, including through grants and calls.
    let end = emitter.expression(right)?;
    Some(emit_scan(
        emitter,
        scan,
        &start,
        &end,
        &body.statements[..body.statements.len() - 1],
    ))
}

fn emit_operand(emitter: &mut Emitter<'_, '_>, operand: Bound) -> String {
    match operand {
        Bound::Local(local) => emitter.value(format!("load i64, ptr %slot.{local}")),
        Bound::Literal(value) => value.to_string(),
    }
}

fn guard_map(emitter: &mut Emitter<'_, '_>, map: &str, fallback: &str) {
    let exists = emitter.value(format!("icmp ne ptr {map}, null"));
    let next = emitter.fresh_label();
    emitter.conditional(&exists, &next, fallback);
    emitter.label(&next);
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
    } else if scan.arrays.keys().any(|path| !path.prefix.is_empty()) {
        "; array nested leaf scan/v1"
    } else {
        "; array leaf scan/v1"
    });
    let active = emitter.value(format!("icmp ult i64 {start}, {end}"));
    emitter.conditional(&active, &guard, &joined);
    emitter.label(&guard);
    let mut maps = BTreeMap::new();
    for (path, scalar) in scan.arrays {
        let root = path.root;
        let handle = emitter.value(format!("load {{ptr,i1}}, ptr %slot.{root}"));
        if scan.write.is_some_and(|write| write.local == root) {
            let granted = emitter.value(format!("extractvalue {{ptr,i1}} {handle}, 1"));
            let ordinary = emitter.fresh_label();
            emitter.conditional(&granted, &checked, &ordinary);
            emitter.label(&ordinary);
        }
        let mut map = emitter.cell_pointer(&handle);
        guard_map(emitter, &map, &checked);
        for axis in &path.prefix {
            let index = emit_operand(emitter, *axis);
            let length = emitter.value(format!("call i64 @__vita_array_length(ptr {map})"));
            let contained = emitter.value(format!("icmp ult i64 {index}, {length}"));
            let next = emitter.fresh_label();
            emitter.conditional(&contained, &next, &checked);
            emitter.label(&next);
            // A nested array stores child map pointers. Reading a valid slot
            // cannot materialize a packed scalar element or change sharing.
            let slot = emitter.value(format!("call ptr @__vita_index_at(ptr {map}, i64 {index})"));
            map = emitter.value(format!("load ptr, ptr {slot}"));
            guard_map(emitter, &map, &checked);
        }
        if scan.bound != LoopBound::Length(root) || !path.prefix.is_empty() {
            let length = emitter.value(format!("call i64 @__vita_array_length(ptr {map})"));
            let contained = emitter.value(format!("icmp ule i64 {end}, {length}"));
            let next = emitter.fresh_label();
            emitter.conditional(&contained, &next, &checked);
            emitter.label(&next);
        }
        maps.insert(path, (map, scalar));
    }
    emitter.branch(&chunk);
    emitter.label(&chunk);

    let index = emitter.value(format!("load i64, ptr %slot.{}", scan.index));
    let mut limit = end.to_owned();
    let raw_scan = scan.write.is_none()
        && maps
            .values()
            .all(|(_, scalar)| emitter.packed_read_width(*scalar).is_some());
    for (path, (map, scalar)) in maps {
        let writing = scan.write.is_some_and(|write| write.local == path.root);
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
        let (stop, raw) = if raw_scan {
            let span = emitter.value(format!(
                "call {{ptr,i64,i64}} @__vita_packed_scan_span(ptr {node}, i64 {at})"
            ));
            let pointer = emitter.value(format!("extractvalue {{ptr,i64,i64}} {span}, 0"));
            let stride = emitter.value(format!("extractvalue {{ptr,i64,i64}} {span}, 1"));
            let length = emitter.value(format!("extractvalue {{ptr,i64,i64}} {span}, 2"));
            let stop = emitter.value(format!("add nuw i64 {index}, {length}"));
            (
                stop,
                Some(RawSpan {
                    pointer,
                    stride,
                    start: index.clone(),
                }),
            )
        } else {
            let length = emitter.value(format!("call i64 @__vita_node_length(ptr {node})"));
            (emitter.value(format!("add i64 {start}, {length}")), None)
        };
        let shorter = emitter.value(format!("icmp ult i64 {stop}, {limit}"));
        limit = emitter.value(format!("select i1 {shorter}, i64 {stop}, i64 {limit}"));
        let contiguous = if !writing && emitter.packed_read_width(scalar).is_some() {
            Some(emitter.value(format!(
                "call ptr @__vita_leaf_contiguous_slots(ptr {node})"
            )))
        } else {
            None
        };
        emitter.scan_leaves.insert(
            path,
            Leaf {
                index: scan.index,
                node,
                start,
                contiguous,
                raw,
            },
        );
    }
    if let Some(write) = scan.write {
        let leaf = &emitter.scan_leaves[&ArrayPath::root(write.local)];
        let (node, start) = (leaf.node.clone(), leaf.start.clone());
        let backing = emitter.value(format!("call ptr @__vita_node_right(ptr {node})"));
        let relative = emitter.value(format!("sub i64 {index}, {start}"));
        let remaining = emitter.value(format!("sub i64 {limit}, {index}"));
        let range = emitter.value(format!(
            "call {{i1,i64}} @__vita_repeat_write_range(ptr {node}, ptr {backing}, i64 {relative}, i64 {remaining})"
        ));
        let has_page = emitter.value(format!("extractvalue {{i1,i64}} {range}, 0"));
        let run = emitter.value(format!("extractvalue {{i1,i64}} {range}, 1"));
        let limit = emitter.value(format!("add nuw i64 {index}, {run}"));
        let prepare_page = emitter.fresh_label();
        let write_page = emitter.fresh_label();
        emitter.conditional(&has_page, &prepare_page, &values);

        let load_leaf = |emitter: &mut Emitter<'_, '_>, index: &str, width| {
            let relative = emitter.value(format!("sub i64 {index}, {start}"));
            emitter.value(format!(
                "call i{width} @__vita_leaf_read_i{width}(ptr {node}, i64 {relative})"
            ))
        };
        emitter.label(&prepare_page);
        // The first value can fail before any storage for this page is needed.
        let (index, data) = emit_store_value(emitter, &statements[0], load_leaf);
        let offset = emitter.value(format!(
            "call i64 @__vita_packed_offset(ptr {node}, i64 {relative})"
        ));
        let table = emitter.value(format!(
            "call ptr @__vita_repeat_write_table(ptr {node}, i64 {offset})"
        ));
        let lane = emitter.value(format!("and i64 {offset}, 31"));
        // For an offset view the underlying page can start before index zero.
        let page = emitter.value(format!("sub i64 {index}, {lane}"));
        let bits = emitter.value(format!("trunc i128 {data} to i64"));
        emitter.line(format!(
            "call void @__vita_repeat_write_scalar(ptr {table}, i64 {lane}, i64 {bits})"
        ));
        let repeat = write.compound.map(|_| {
            let cache = emitter.value(format!(
                "call ptr @__vita_repeat_cached_entries(ptr {backing}, i64 {offset})"
            ));
            let seed = emitter.value(format!(
                "call i64 @__vita_packed_value(ptr {backing}, i64 {offset})"
            ));
            (cache, seed)
        });
        next_value(emitter, scan.index, &limit, &write_page, &next_chunk);
        emitter.label(&write_page);
        let (index, data) = emit_store_value(emitter, &statements[0], |emitter, index, width| {
            let (cache, seed) = repeat.as_ref().expect("verified compound page");
            let lane = emitter.value(format!("sub i64 {index}, {page}"));
            let data = emitter.value(format!(
                "call i64 @__vita_repeat_read_scalar(ptr {table}, ptr {cache}, i64 {lane}, i64 {seed})"
            ));
            if width == 64 {
                data
            } else {
                emitter.value(format!("trunc i64 {data} to i{width}"))
            }
        });
        let lane = emitter.value(format!("sub i64 {index}, {page}"));
        let bits = emitter.value(format!("trunc i128 {data} to i64"));
        emitter.line(format!(
            "call void @__vita_repeat_write_scalar(ptr {table}, i64 {lane}, i64 {bits})"
        ));
        next_value(emitter, scan.index, &limit, &write_page, &next_chunk);

        emitter.label(&values);
        let (index, data) = emit_store_value(emitter, &statements[0], load_leaf);
        let relative = emitter.value(format!("sub i64 {index}, {start}"));
        emitter.line(format!(
            "call void @__vita_leaf_write_scalar(ptr {node}, ptr {backing}, i64 {relative}, i128 {data})"
        ));
        next_value(emitter, scan.index, &limit, &values, &next_chunk);
    } else {
        if raw_scan {
            let direct = emitter.fresh_label();
            let lookup = emitter.fresh_label();
            let pointers: Vec<_> = emitter
                .scan_leaves
                .values()
                .map(|leaf| leaf.raw.as_ref().unwrap().pointer.clone())
                .collect();
            let mut eligible = "true".to_owned();
            for pointer in pointers {
                let valid = emitter.value(format!("icmp ne ptr {pointer}, null"));
                eligible = emitter.value(format!("and i1 {eligible}, {valid}"));
            }
            emitter.conditional(&eligible, &direct, &lookup);
            emitter.label(&direct);
            emit_read_updates(emitter, statements);
            next_value(emitter, scan.index, &limit, &direct, &next_chunk);
            emitter.label(&lookup);
            for leaf in emitter.scan_leaves.values_mut() {
                leaf.raw = None;
            }
        }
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

fn emit_store_value(
    emitter: &mut Emitter<'_, '_>,
    statement: &Statement,
    load_left: impl FnOnce(&mut Emitter<'_, '_>, &str, u32) -> String,
) -> (String, String) {
    let Store {
        index: at,
        value: payload,
        compound,
        span,
        ..
    } = scan_store(statement).expect("verified scalar store");
    let index = emitter.expression(at).expect("verified induction local");
    let scalar = payload.ty.scalar().unwrap();
    let left = compound.map(|_| {
        let width = emitter
            .packed_read_width(scalar)
            .expect("verified packed scalar");
        load_left(emitter, &index, width)
    });
    let right = emitter
        .expression(payload)
        .expect("verified scalar expression");
    let value = if let Some(operation) = compound {
        emitter.arithmetic(operation, &left.unwrap(), &right, scalar, span)
    } else {
        right
    };
    let data = emitter.widen_cell_data(value, scalar.bits());
    (index, data)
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
        let path = ArrayPath::derive(&self.function.locals, array)?;
        let leaf = self.scan_leaves.get(&path)?;
        if word_local(index) != Some(leaf.index) {
            return None;
        }
        if let Some(raw) = leaf.raw.clone() {
            let index = self.expression(index).expect("verified induction local");
            let relative = self.value(format!("sub i64 {index}, {}", raw.start));
            let offset = self.value(format!("mul i64 {relative}, {}", raw.stride));
            let address = self.value(format!(
                "getelementptr inbounds i8, ptr {}, i64 {offset}",
                raw.pointer
            ));
            return Some(self.value(format!("load i{}, ptr {address}, align 4", scalar.bits())));
        }
        let Leaf {
            node,
            start,
            contiguous,
            ..
        } = leaf;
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
        let nested_array = Type::CellArray(Box::new(array.clone()), None);
        let locals = [
            local(WORD),
            local(WORD),
            local(WORD),
            local(array.clone()),
            local(WORD),
            local(nested_array.clone()),
        ];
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
                                array: Box::new(expression(array.clone(), Expr::Local(3))),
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
        let mut write_locals = locals.clone();
        let scalar = Scalar::Integer {
            bits: 32,
            signed: true,
        };
        write_locals[3].ty = Type::CellArray(Box::new(Type::Cell(scalar)), None);
        let mut writer = body.clone();
        writer.statements[0] = Statement::CellArrayUpdate {
            local: 3,
            index: index(),
            value: expression(Type::Scalar(scalar), Expr::Integer(2)),
            compound: Some(Binary::Add),
            shared: false,
            span: condition.span,
        };
        let write_proof = Scan::derive(&write_locals, &condition, &writer).unwrap();
        assert!(write_proof.verify(&write_locals, &condition, &writer));
        let mut forged_operation = Scan::derive(&write_locals, &condition, &writer).unwrap();
        forged_operation.write.as_mut().unwrap().compound = Some(Binary::Multiply);
        assert!(!forged_operation.verify(&write_locals, &condition, &writer));

        let mut shared_writer = writer.clone();
        let Statement::CellArrayUpdate { shared, .. } = &mut shared_writer.statements[0] else {
            unreachable!()
        };
        *shared = true;
        assert!(!write_proof.verify(&write_locals, &condition, &shared_writer));

        let Statement::CellArrayUpdate { value, .. } = &mut writer.statements[0] else {
            unreachable!()
        };
        value.kind = Expr::Call {
            function: 0,
            arguments: vec![],
        };
        assert!(!write_proof.verify(&write_locals, &condition, &writer));

        let mut forged = Scan::derive(&locals, &condition, &body).unwrap();
        forged.write = Some(Write {
            local: 3,
            compound: None,
        });
        assert!(!forged.verify(&locals, &condition, &body));
        forged.write = None;
        forged.arrays.clear();
        assert!(!forged.verify(&locals, &condition, &body));
        forged.arrays.insert(ArrayPath::root(3), Scalar::Usize);
        forged.bound = LoopBound::Operand(Bound::Literal(2));
        assert!(!forged.verify(&locals, &condition, &body));
        let mut length_condition = condition.clone();
        if let Expr::Compare { right, .. } = &mut length_condition.kind {
            right.kind = Expr::CellArrayLength(Box::new(expression(array.clone(), Expr::Local(3))));
        }
        let mut length_proof = Scan::derive(&locals, &length_condition, &body).unwrap();
        assert_eq!(length_proof.bound, LoopBound::Length(3));
        assert!(length_proof.verify(&locals, &length_condition, &body));
        length_proof.bound = LoopBound::Length(5);
        assert!(!length_proof.verify(&locals, &length_condition, &body));
        let mut rebound = body.clone();
        if let Statement::Assign { local, .. } = &mut rebound.statements[0] {
            *local = 1;
        }
        assert!(!proof.verify(&locals, &condition, &rebound));
        let mut releases = body.clone();
        releases.statements.insert(0, Statement::ReleaseCell(3));
        assert!(!proof.verify(&locals, &condition, &releases));
        let mut nested = body.clone();
        if let Statement::Assign { value, .. } = &mut nested.statements[0]
            && let Expr::CellRead(cell) = &mut value.kind
            && let Expr::CellArrayIndex { array: row, .. } = &mut cell.kind
        {
            **row = expression(
                array,
                Expr::CellArrayIndex {
                    array: Box::new(expression(nested_array, Expr::Local(5))),
                    index: Box::new(expression(WORD, Expr::Local(4))),
                },
            );
        } else {
            unreachable!();
        }
        let nested_proof = Scan::derive(&locals, &condition, &nested).unwrap();
        assert!(nested_proof.verify(&locals, &condition, &nested));
        assert!(!nested_proof.verify(&locals, &condition, &body));
        let mut forged_path = Scan::derive(&locals, &condition, &nested).unwrap();
        forged_path.arrays = BTreeMap::from([(
            ArrayPath {
                root: 5,
                prefix: vec![Bound::Literal(0)],
            },
            Scalar::Usize,
        )]);
        assert!(!forged_path.verify(&locals, &condition, &nested));
        nested.statements.insert(
            0,
            Statement::Assign {
                local: 4,
                value: expression(WORD, Expr::Integer(0)),
            },
        );
        assert!(!nested_proof.verify(&locals, &condition, &nested));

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
