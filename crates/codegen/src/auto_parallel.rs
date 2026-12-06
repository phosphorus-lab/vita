//! Experimental, proof-gated parallel reduction for hosted usize range counts.
//! Workers read copied words or a scoped read-only array map. Checked IR must
//! account for every effect before codegen can publish either to workers.

use super::dense_array::word_local;
use super::dense_count::{Bound, CountLoop};
use super::{Binary, Block, Emitter, Expression, ExpressionKind, Scalar, Type};
use std::fmt::Write;

const MIN_TRIP: u64 = 1 << 20;

enum Word {
    Index,
    Capture(usize),
    Literal(i128),
    Binary(Binary, Box<Word>, Box<Word>),
}

impl Word {
    fn verify(expr: &Expression, spec: &CountLoop<'_>, captures: &mut Vec<usize>) -> Option<Self> {
        if expr.ty != Type::Scalar(Scalar::Usize) {
            return None;
        }
        if let Some(local) = word_local(expr) {
            if local == spec.index {
                return Some(Self::Index);
            }
            if local == spec.counter {
                return None;
            }
            let slot = captures
                .iter()
                .position(|&v| v == local)
                .unwrap_or_else(|| {
                    captures.push(local);
                    captures.len() - 1
                });
            return Some(Self::Capture(slot));
        }
        match &expr.kind {
            ExpressionKind::Integer(n) => Some(Self::Literal(*n)),
            ExpressionKind::CheckedBinary {
                operation,
                left,
                right,
            } if operation.arithmetic() => Some(Self::Binary(
                *operation,
                Box::new(Self::verify(left, spec, captures)?),
                Box::new(Self::verify(right, spec, captures)?),
            )),
            _ => None,
        }
    }

    fn varies(&self) -> bool {
        match self {
            Self::Index => true,
            Self::Binary(_, l, r) => l.varies() || r.varies(),
            _ => false,
        }
    }

    // Reject intervals that might trap. Only after these guards can the
    // worker use plain LLVM arithmetic, in any order, without losing an error.
    fn range(&self, proof: &mut Guards<'_, '_, '_>) -> (String, String) {
        let exact = match self {
            Self::Index => return (proof.start.clone(), proof.last.clone()),
            Self::Literal(n) => n.to_string(),
            Self::Capture(i) => proof.values[*i].clone(),
            Self::Binary(op, left, right) => {
                let (amin, amax) = left.range(proof);
                let (bmin, bmax) = right.range(proof);
                let ir = &mut proof.ir;
                return match op {
                    Binary::Add | Binary::Multiply => {
                        let op = if *op == Binary::Add { "add" } else { "mul" };
                        let pair = ir.value(format!(
                            "call {{i64,i1}} @llvm.u{op}.with.overflow.i64(i64 {amax}, i64 {bmax})"
                        ));
                        let failed = ir.value(format!("extractvalue {{i64,i1}} {pair}, 1"));
                        let safe = ir.value(format!("xor i1 {failed}, true"));
                        let hi = ir.value(format!("extractvalue {{i64,i1}} {pair}, 0"));
                        let lo = ir.value(format!("{op} i64 {amin}, {bmin}"));
                        proof.require(&safe);
                        (lo, hi)
                    }
                    Binary::Subtract => {
                        let safe = ir.value(format!("icmp uge i64 {amin}, {bmax}"));
                        let lo = ir.value(format!("sub i64 {amin}, {bmax}"));
                        let hi = ir.value(format!("sub i64 {amax}, {bmin}"));
                        proof.require(&safe);
                        (lo, hi)
                    }
                    Binary::Divide | Binary::Remainder => {
                        let safe = ir.value(format!("icmp ne i64 {bmin}, 0"));
                        proof.require(&safe);
                        // Both quotient and remainder are in [0, dividend].
                        ("0".into(), amax)
                    }
                    _ => unreachable!("verified arithmetic"),
                };
            }
        };
        (exact.clone(), exact)
    }

    fn worker_value(&self, code: &mut String, register: &mut usize) -> String {
        match self {
            Self::Index => "%i".into(),
            Self::Capture(i) => format!("%capture.{i}"),
            Self::Literal(n) => n.to_string(),
            Self::Binary(op, left, right) => {
                let l = left.worker_value(code, register);
                let r = right.worker_value(code, register);
                let name = format!("%calc.{}", *register);
                *register += 1;
                let op = match op {
                    Binary::Add => "add nuw",
                    Binary::Subtract => "sub nuw",
                    Binary::Multiply => "mul nuw",
                    Binary::Divide => "udiv",
                    Binary::Remainder => "urem",
                    _ => unreachable!("verified arithmetic"),
                };
                writeln!(code, "  {name} = {op} i64 {l}, {r}").unwrap();
                name
            }
        }
    }
}

struct Guards<'a, 'p, 'g> {
    ir: &'a mut Emitter<'p, 'g>,
    start: String,
    last: String,
    values: Vec<String>,
    fallback: &'a str,
}

impl Guards<'_, '_, '_> {
    fn require(&mut self, condition: &str) {
        let yes = self.ir.fresh_label();
        self.ir.conditional(condition, &yes, self.fallback);
        self.ir.label(&yes);
    }
}

fn worker(name: &str, captures: usize, comparison: &str) -> String {
    let mut code = format!(
        "{name}.grain = internal global i64 0, align 8\ndefine internal i64 {name}(ptr %ctx, i64 %chunk) {{\nentry:\n"
    );
    // Context layout: [up to nine chunk boundaries, read-only scalar captures...].
    code.push_str("  %lo.ptr = getelementptr i64, ptr %ctx, i64 %chunk\n  %hi.ptr = getelementptr i64, ptr %lo.ptr, i64 1\n  %lo = load i64, ptr %lo.ptr\n  %hi = load i64, ptr %hi.ptr\n");
    for i in 0..captures {
        writeln!(code,"  %ptr.{i} = getelementptr i64, ptr %ctx, i64 {}\n  %capture.{i} = load i64, ptr %ptr.{i}",i+9).unwrap();
    }
    code.push_str("  br label %loop\nloop:\n  %i = phi i64 [ %lo, %entry ], [ %next, %loop ]\n  %count = phi i64 [ 0, %entry ], [ %sum, %loop ]\n");
    code.push_str(comparison);
    code.push_str("  %bit = zext i1 %matches to i64\n  %sum = add nuw i64 %count, %bit\n  %next = add nuw i64 %i, 1\n  %more = icmp ult i64 %next, %hi\n  br i1 %more, label %loop, label %done\ndone:\n  ret i64 %sum\n}\n");
    code
}

/// A managed i32 map can be borrowed until the scoped join: CountLoop admits
/// no calls or writes to the map or its aliases, and its raw value reader
/// neither materializes element cells nor updates reference counts.
fn array_source(
    ir: &Emitter<'_, '_>,
    spec: &CountLoop<'_>,
    lhs: &Expression,
    rhs: &Expression,
) -> Option<(usize, i128)> {
    let ExpressionKind::CellRead(cell) = &lhs.kind else {
        return None;
    };
    let (slot, base, index) = super::dense_array::direct_read(cell)?;
    let ExpressionKind::Integer(needle) = rhs.kind else {
        return None;
    };
    if lhs.ty != Type::Scalar(super::PACKED_I32)
        || rhs.ty != lhs.ty
        || !matches!(base.kind, ExpressionKind::Local(_))
        || word_local(index) != Some(spec.index)
        || ir.dense_arrays.contains_key(&slot)
    {
        return None;
    }
    Some((slot, needle))
}

pub(super) fn emit(
    ir: &mut Emitter<'_, '_>,
    condition: &Expression,
    body: &Block,
) -> Option<String> {
    if !ir.globals.auto_parallel {
        return None;
    }
    let spec = CountLoop::verify(condition, body)?;
    let ExpressionKind::Compare {
        operation,
        left,
        right,
    } = &spec.predicate.kind
    else {
        return None;
    };
    let predicate = match operation {
        Binary::Equal => "eq",
        Binary::NotEqual => "ne",
        Binary::Less => "ult",
        Binary::LessEqual => "ule",
        Binary::Greater => "ugt",
        Binary::GreaterEqual => "uge",
        _ => return None,
    };
    let mut captures = Vec::new();
    let array = array_source(ir, &spec, left, right);
    let mut comparison = String::new();
    let mut arithmetic = None;
    let (min_trip, rule, capture_count) = if let Some((_, needle)) = array {
        // Unlike usize arithmetic, i32 array ordering is signed.
        let predicate = match operation {
            Binary::Less => "slt",
            Binary::LessEqual => "sle",
            Binary::Greater => "sgt",
            Binary::GreaterEqual => "sge",
            _ => predicate,
        };
        writeln!(comparison, "  %map = inttoptr i64 %capture.0 to ptr\n  %element = call i32 @__vita_array_read_i32(ptr %map, i64 %i)\n  %matches = icmp {predicate} i32 %element, {needle}").unwrap();
        // A managed read traverses the logical index map on every iteration.
        (65_536, "array-count/v1", 1)
    } else {
        let left = Word::verify(left, &spec, &mut captures)?;
        let right = Word::verify(right, &spec, &mut captures)?;
        if !left.varies() && !right.varies() {
            return None;
        }
        let mut reg = 0;
        let lhs = left.worker_value(&mut comparison, &mut reg);
        let rhs = right.worker_value(&mut comparison, &mut reg);
        writeln!(comparison, "  %matches = icmp {predicate} i64 {lhs}, {rhs}").unwrap();
        arithmetic = Some((left, right));
        (MIN_TRIP, "range-count/v1", captures.len())
    };

    let name = format!(
        "@__vita_auto_range_count_{}",
        ir.globals.count_workers.len()
    );
    ir.globals
        .count_workers
        .push(worker(&name, capture_count, &comparison));
    let serial = ir.fresh_label();
    let validate = ir.fresh_label();
    let commit = ir.fresh_label();
    let joined = ir.fresh_label();
    ir.line(format!(
        "; auto-parallel {rule} line {}",
        condition.span.line
    ));
    let start = ir.value(format!("load i64, ptr %slot.{}", spec.index));
    let end = match spec.end {
        Bound::Local(slot) => ir.value(format!("load i64, ptr %slot.{slot}")),
        Bound::Literal(value) => value.to_string(),
    };
    let nonempty = ir.value(format!("icmp ult i64 {start}, {end}"));
    let trip = ir.value(format!("sub i64 {end}, {start}"));
    let large = ir.value(format!("icmp uge i64 {trip}, {min_trip}"));
    let candidate = ir.value(format!("and i1 {nonempty}, {large}"));
    ir.conditional(&candidate, &validate, &serial);
    ir.label(&validate);
    let last = ir.value(format!("sub nuw i64 {end}, 1"));
    let values = captures
        .iter()
        .map(|slot| ir.value(format!("load i64, ptr %slot.{slot}")))
        .collect();
    let initial = ir.value(format!("load i64, ptr %slot.{}", spec.counter));
    let room = ir.value(format!("xor i64 {trip}, -1"));
    let fits = ir.value(format!("icmp ule i64 {initial}, {room}"));
    let mut proof = Guards {
        ir,
        start: start.clone(),
        last,
        values,
        fallback: &serial,
    };
    proof.require(&fits);
    if let Some((left, right)) = arithmetic {
        left.range(&mut proof);
        right.range(&mut proof);
    }
    if let Some((slot, _)) = array {
        let reference = proof
            .ir
            .value(format!("load {{ ptr, i1 }}, ptr %slot.{slot}"));
        let map = proof.ir.cell_pointer(&reference);
        let len = proof
            .ir
            .value(format!("call i64 @__vita_array_length(ptr {map})"));
        let inside = proof.ir.value(format!("icmp ule i64 {end}, {len}"));
        proof.require(&inside);
        let address = proof.ir.value(format!("ptrtoint ptr {map} to i64"));
        proof.values.push(address);
    }
    let values = proof.values;
    let capacity = ir.value(format!("udiv i64 {trip}, {}", min_trip / 2));
    let ctx = ir.primitive_slot(format!("[{} x i64]", 9 + values.len()));
    for (i, v) in values.into_iter().enumerate() {
        let i = 9 + i;
        let ptr = ir.value(format!("getelementptr inbounds i64, ptr {ctx}, i64 {i}"));
        ir.line(format!("store i64 {v}, ptr {ptr}"));
    }
    let count = ir.value(format!(
        "call i64 @__vita_auto_count_chunks(ptr {name}.grain, ptr {name}, ptr {ctx}, i64 {start}, i64 {end}, i64 {capacity})"
    ));
    // A sentinel can coincide with a valid maximal count. Replaying the
    // original pure loop in that case also yields the correct result.
    let success = ir.value(format!("icmp ne i64 {count}, -1"));
    ir.conditional(&success, &commit, &serial);
    ir.label(&commit);
    let total = ir.value(format!("add nuw i64 {initial}, {count}"));
    ir.line(format!("store i64 {total}, ptr %slot.{}", spec.counter));
    ir.line(format!("store i64 {end}, ptr %slot.{}", spec.index));
    ir.branch(&joined);
    ir.label(&serial);
    Some(joined)
}
