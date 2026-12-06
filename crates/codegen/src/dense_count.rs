//! Guarded reduction for side-effect-free counting over a dense array.

use super::dense_array::word_local;
use super::{Binary, Block, Emitter, Expression, ExpressionKind, Scalar, Statement, Type};

struct Count {
    index: usize,
    counter: usize,
    end: Bound,
    array: usize,
    length: usize,
    element_bits: u32,
    storage_bits: u32,
    needle: i128,
    predicate: &'static str,
}

pub(super) enum Bound {
    Local(usize),
    Literal(i128),
}

const USIZE: Type = Type::Scalar(Scalar::Usize);

pub(super) fn increment(statement: &Statement) -> Option<usize> {
    if let Statement::Assign { local, value } = statement
        && let ExpressionKind::CheckedBinary {
            operation: Binary::Add,
            left,
            right,
        } = &value.kind
        && value.ty == USIZE
        && word_local(left) == Some(*local)
        && right.ty == USIZE
        && matches!(right.kind, ExpressionKind::Integer(1))
    {
        Some(*local)
    } else {
        None
    }
}

fn plain(block: &Block) -> bool {
    !block.returns && block.locals.is_empty()
}

/// Every effect in the body is accounted for: increment index, conditionally
/// increment a distinct counter, and evaluate the supplied predicate.
pub(super) struct CountLoop<'a> {
    pub index: usize,
    pub counter: usize,
    pub end: Bound,
    pub predicate: &'a Expression,
}

impl<'a> CountLoop<'a> {
    pub(super) fn verify(condition: &Expression, body: &'a Block) -> Option<Self> {
        let ExpressionKind::Compare {
            operation: Binary::Less,
            left,
            right,
        } = &condition.kind
        else {
            return None;
        };
        let index = word_local(left)?;
        let end = match right.kind {
            ExpressionKind::Local(local) if right.ty == USIZE && local != index => {
                Bound::Local(local)
            }
            ExpressionKind::Integer(value) if right.ty == USIZE => Bound::Literal(value),
            _ => return None,
        };
        let [
            Statement::If {
                condition,
                then_block,
                else_block,
            },
            step,
        ] = body.statements.as_slice()
        else {
            return None;
        };
        let [increment_count] = then_block.statements.as_slice() else {
            return None;
        };
        if !plain(body)
            || !plain(then_block)
            || !plain(else_block)
            || !else_block.statements.is_empty()
            || increment(step)? != index
        {
            return None;
        }
        let counter = increment(increment_count)?;
        if counter == index || word_local(right) == Some(counter) {
            return None;
        }
        Some(Self {
            index,
            counter,
            end,
            predicate: condition,
        })
    }
}

impl Count {
    fn verify(emitter: &Emitter<'_, '_>, condition: &Expression, body: &Block) -> Option<Self> {
        let CountLoop {
            index,
            counter,
            end,
            predicate,
        } = CountLoop::verify(condition, body)?;
        let ExpressionKind::Compare {
            operation,
            left,
            right,
        } = &predicate.kind
        else {
            return None;
        };
        let predicate = match operation {
            Binary::Equal => "eq",
            Binary::NotEqual => "ne",
            _ => return None,
        };
        let ExpressionKind::CellRead(cell) = &left.kind else {
            return None;
        };
        let ExpressionKind::Integer(needle) = right.kind else {
            return None;
        };
        let (array, base, at) = super::dense_array::direct_read(cell)?;
        let dense = emitter.dense_arrays.get(&array)?;
        // Last-use releases here would have to be replayed. This pattern
        // requires a direct base with no cleanup hidden inside the load.
        if !dense.scalar.integer()
            || !matches!(base.kind, ExpressionKind::Local(_))
            || word_local(at) != Some(index)
            || left.ty != Type::Scalar(dense.scalar)
            || right.ty != left.ty
            || u32::try_from(dense.values.len()).is_err()
        {
            return None;
        }
        Some(Self {
            index,
            counter,
            end,
            array,
            length: dense.values.len(),
            element_bits: dense.scalar.bits(),
            storage_bits: dense.storage_bits(),
            needle,
            predicate,
        })
    }
}

/// Emit a fast path followed by a label for the original checked loop.
/// The caller joins the checked exit at the returned label.
pub(super) fn emit(
    emitter: &mut Emitter<'_, '_>,
    condition: &Expression,
    body: &Block,
) -> Option<String> {
    let count = Count::verify(emitter, condition, body)?;
    let test = emitter.fresh_label();
    let preheader = emitter.fresh_label();
    let reduce = emitter.fresh_label();
    let commit = emitter.fresh_label();
    let checked = emitter.fresh_label();
    let joined = emitter.fresh_label();
    let start = emitter.value(format!("load i64, ptr %slot.{}", count.index));
    let end = match count.end {
        Bound::Local(local) => emitter.value(format!("load i64, ptr %slot.{local}")),
        Bound::Literal(value) => value.to_string(),
    };
    let non_empty = emitter.value(format!("icmp ult i64 {start}, {end}"));
    emitter.conditional(&non_empty, &test, &joined);
    emitter.label(&test);
    let initial = emitter.value(format!("load i64, ptr %slot.{}", count.counter));
    let trip = emitter.value(format!("sub nuw i64 {end}, {start}"));
    let room = emitter.value(format!("xor i64 {trip}, -1"));
    let no_overflow = emitter.value(format!("icmp ule i64 {initial}, {room}"));
    let in_bounds = emitter.value(format!("icmp ule i64 {end}, {}", count.length));
    let valid = emitter.value(format!("and i1 {no_overflow}, {in_bounds}"));
    emitter.conditional(&valid, &preheader, &checked);
    emitter.label(&preheader);
    emitter.branch(&reduce);

    // Each index is in [start, end), and [start, end) lies within the
    // dense allocation. At most one match per index bounds the reduction
    // and the final addition. The checked fallback preserves all errors
    // and their original ordering if either guard fails.
    emitter.label(&reduce);
    let next = format!("%dense.count.index.{reduce}");
    let sum = format!("%dense.count.sum.{reduce}");
    let index = emitter.value(format!(
        "phi i64 [ {start}, %{preheader} ], [ {next}, %{reduce} ]"
    ));
    // One match per element bounds the private total. Narrow byte-array
    // reductions let the vectorizer count more matches per register.
    let sum_bits = if count.storage_bits == 8 && u16::try_from(count.length).is_ok() {
        16
    } else {
        32
    };
    let previous = emitter.value(format!(
        "phi i{sum_bits} [ 0, %{preheader} ], [ {sum}, %{reduce} ]"
    ));
    let storage_bits = count.storage_bits;
    let bits = count.element_bits;
    let address = emitter.value(format!(
        "getelementptr inbounds i{storage_bits}, ptr %slot.{}, i64 {index}",
        count.array
    ));
    let element = emitter.value(format!("load i{storage_bits}, ptr {address}"));
    let element = if storage_bits == bits {
        element
    } else {
        emitter.value(format!("zext i{storage_bits} {element} to i{bits}"))
    };
    let matches = emitter.value(format!(
        "icmp {} i{bits} {element}, {}",
        count.predicate, count.needle
    ));
    let match_count = emitter.value(format!("zext i1 {matches} to i{sum_bits}"));
    emitter.line(format!(
        "{sum} = add nuw i{sum_bits} {previous}, {match_count}"
    ));
    emitter.line(format!("{next} = add nuw i64 {index}, 1"));
    let again = emitter.value(format!("icmp ult i64 {next}, {end}"));
    emitter.conditional(&again, &reduce, &commit);

    emitter.label(&commit);
    let matches = emitter.value(format!("zext i{sum_bits} {sum} to i64"));
    let total = emitter.value(format!("add nuw i64 {initial}, {matches}"));
    emitter.line(format!("store i64 {total}, ptr %slot.{}", count.counter));
    emitter.line(format!("store i64 {end}, ptr %slot.{}", count.index));
    emitter.branch(&joined);
    emitter.label(&checked);
    Some(joined)
}
