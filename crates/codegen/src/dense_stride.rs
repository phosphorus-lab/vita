//! Lower side-effect-free strided fills without checking each individual store.

use super::{
    Binary, Block, CellProjection, Emitter, Expression, ExpressionKind, Scalar, Statement, Type,
    dense_array,
};

use dense_array::word_local;

enum Step {
    Local(usize),
    Table {
        array: usize,
        index: usize,
        length: usize,
        bits: u32,
    },
}

pub(super) fn emit(
    emitter: &mut Emitter<'_, '_>,
    condition: &Expression,
    body: &Block,
) -> Option<String> {
    // The only effects admitted here are a literal store and an advancing
    // usize local. Anything with cleanup, shared identities or side effects
    // in the index or stride must execute through the ordinary lowering.
    let ExpressionKind::Compare {
        operation: Binary::Less,
        left,
        right,
    } = &condition.kind
    else {
        return None;
    };
    let index = word_local(left)?;
    let bound = word_local(right)?;
    let [
        Statement::CellPathRebind {
            local: array,
            path,
            value,
            shared: false,
            ..
        },
        Statement::Assign {
            local,
            value: increment,
        },
    ] = body.statements.as_slice()
    else {
        return None;
    };
    let [CellProjection::Index(at)] = path.as_slice() else {
        return None;
    };
    if body.returns || !body.locals.is_empty() || *local != index || bound == index {
        return None;
    }
    let origin = match &at.kind {
        _ if word_local(at) == Some(index) => None,
        ExpressionKind::CheckedBinary {
            operation: Binary::Subtract,
            left,
            right,
        } if word_local(left) == Some(index) => {
            let base = word_local(right)?;
            if base == index {
                return None;
            }
            Some(base)
        }
        _ => return None,
    };
    let ExpressionKind::Integer(fill) = dense_array::fresh_element(value)?.kind else {
        return None;
    };
    let ExpressionKind::CheckedBinary {
        operation: Binary::Add,
        left,
        right,
    } = &increment.kind
    else {
        return None;
    };
    if word_local(left)? != index || right.ty != Type::Scalar(Scalar::Usize) {
        return None;
    }
    let target = emitter.dense_arrays.get(array)?;
    if !target.scalar.integer() {
        return None;
    }
    let bits = target.storage_bits();
    let length = target.values.len();
    let step = if let Some(local) = word_local(right) {
        if local == index {
            return None;
        }
        Step::Local(local)
    } else {
        let ExpressionKind::CellRead(cell) = &right.kind else {
            return None;
        };
        let (source, base, at) = dense_array::direct_read(cell)?;
        let at = word_local(at)?;
        if !matches!(base.kind, ExpressionKind::Local(_)) || source == *array || at == index {
            return None;
        }
        let table = emitter.dense_arrays.get(&source)?;
        if table.scalar != Scalar::Usize {
            return None;
        }
        Step::Table {
            array: source,
            index: at,
            length: table.values.len(),
            bits: table.storage_bits(),
        }
    };

    let checked = emitter.fresh_label();
    let joined = emitter.fresh_label();
    let validate = emitter.fresh_label();
    let setup = emitter.fresh_label();
    let header = emitter.fresh_label();
    let group = emitter.fresh_label();
    let tail = emitter.fresh_label();
    let one = emitter.fresh_label();
    let done = emitter.fresh_label();
    let start = emitter.value(format!("load i64, ptr %slot.{index}"));
    let end = emitter.value(format!("load i64, ptr %slot.{bound}"));
    let nonempty = emitter.value(format!("icmp ult i64 {start}, {end}"));
    emitter.conditional(&nonempty, &validate, &joined);
    emitter.label(&validate);
    // A segmented buffer can be addressed by an absolute loop index minus
    // its fixed origin. Do the subtraction once. A wrapped result is never
    // used as an address unless the lower bound and the full window pass.
    let origin = origin.map(|slot| emitter.value(format!("load i64, ptr %slot.{slot}")));
    let (start, end, range) = if let Some(base) = &origin {
        let lower = emitter.value(format!("icmp uge i64 {start}, {base}"));
        let first = emitter.value(format!("sub i64 {start}, {base}"));
        let limit = emitter.value(format!("sub i64 {end}, {base}"));
        let upper = emitter.value(format!("icmp ule i64 {limit}, {length}"));
        let window = emitter.value(format!("and i1 {lower}, {upper}"));
        // The final source-level increment may overshoot end. The fast path
        // allows steps up to length, so reserve that much room at the top.
        let headroom = emitter.value(format!("icmp ule i64 {end}, {}", u64::MAX - length as u64));
        let safe = emitter.value(format!("and i1 {window}, {headroom}"));
        (first, limit, safe)
    } else {
        let range = emitter.value(format!("icmp ule i64 {end}, {length}"));
        (start, end, range)
    };
    let stride = match step {
        Step::Local(local) => emitter.value(format!("load i64, ptr %slot.{local}")),
        Step::Table {
            array,
            index,
            length,
            bits,
        } => {
            let at = emitter.value(format!("load i64, ptr %slot.{index}"));
            let valid = emitter.value(format!("icmp ult i64 {at}, {length}"));
            let read = emitter.fresh_label();
            emitter.conditional(&valid, &read, &checked);
            emitter.label(&read);
            let ptr = emitter.value(format!(
                "getelementptr inbounds i{bits}, ptr %slot.{array}, i64 {at}"
            ));
            let value = emitter.value(format!("load i{bits}, ptr {ptr}"));
            if bits == 64 {
                value
            } else {
                emitter.value(format!("zext i{bits} {value} to i64"))
            }
        }
    };
    // 1 <= step <= length bounds even the speculative four-step calculation
    // by five times the dense allocation's small, fixed number of elements.
    let minus_one = emitter.value(format!("sub i64 {stride}, 1"));
    let bounded = emitter.value(format!("icmp ult i64 {minus_one}, {length}"));
    let fast = emitter.value(format!("and i1 {range}, {bounded}"));
    emitter.conditional(&fast, &setup, &checked);
    emitter.label(&setup);
    let twice = emitter.value(format!("shl nuw i64 {stride}, 1"));
    let thrice = emitter.value(format!("add nuw i64 {twice}, {stride}"));
    let four = emitter.value(format!("shl nuw i64 {stride}, 2"));
    emitter.branch(&header);
    emitter.label(&header);
    let advance = format!("%dense.stride.group.{header}");
    let current = emitter.value(format!(
        "phi i64 [ {start}, %{setup} ], [ {advance}, %{group} ]"
    ));
    let fourth = emitter.value(format!("add nuw i64 {current}, {thrice}"));
    let fits = emitter.value(format!("icmp ult i64 {fourth}, {end}"));
    emitter.conditional(&fits, &group, &tail);
    emitter.label(&group);
    let second = emitter.value(format!("add nuw i64 {current}, {stride}"));
    let third = emitter.value(format!("add nuw i64 {current}, {twice}"));
    let store = |emitter: &mut Emitter<'_, '_>, at: &str| {
        let ptr = emitter.value(format!(
            "getelementptr inbounds i{bits}, ptr %slot.{array}, i64 {at}"
        ));
        emitter.line(format!("store i{bits} {fill}, ptr {ptr}"));
    };
    for at in [&current, &second, &third, &fourth] {
        store(emitter, at);
    }
    emitter.line(format!("{advance} = add nuw i64 {current}, {four}"));
    emitter.branch(&header);
    emitter.label(&tail);
    let next = format!("%dense.stride.next.{tail}");
    let at = emitter.value(format!(
        "phi i64 [ {current}, %{header} ], [ {next}, %{one} ]"
    ));
    let more = emitter.value(format!("icmp ult i64 {at}, {end}"));
    emitter.conditional(&more, &one, &done);
    emitter.label(&one);
    store(emitter, &at);
    emitter.line(format!("{next} = add nuw i64 {at}, {stride}"));
    emitter.branch(&tail);
    emitter.label(&done);
    let final_index = match origin {
        Some(base) => emitter.value(format!("add nuw i64 {at}, {base}")),
        None => at,
    };
    emitter.line(format!("store i64 {final_index}, ptr %slot.{index}"));
    emitter.branch(&joined);
    emitter.label(&checked);
    Some(joined)
}
