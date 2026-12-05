//! Experimental, proof-gated parallel reduction for hosted usize range counts.
//! Workers can only see an index and copied words. The verifier accepts no
//! addresses, calls, I/O, cleanup or stores apart from the two private reductions.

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

fn worker(name: &str, captures: usize, left: &Word, predicate: &str, right: &Word) -> String {
    let mut code = format!("define internal i64 {name}(ptr %ctx, i64 %half) {{\nentry:\n");
    // Context layout: [start, midpoint, end, read-only scalar captures...].
    code.push_str("  %lo.ptr = getelementptr i64, ptr %ctx, i64 %half\n  %hi.ptr = getelementptr i64, ptr %lo.ptr, i64 1\n  %lo = load i64, ptr %lo.ptr\n  %hi = load i64, ptr %hi.ptr\n");
    for i in 0..captures {
        writeln!(code,"  %ptr.{i} = getelementptr i64, ptr %ctx, i64 {}\n  %capture.{i} = load i64, ptr %ptr.{i}",i+3).unwrap();
    }
    code.push_str("  br label %loop\nloop:\n  %i = phi i64 [ %lo, %entry ], [ %next, %loop ]\n  %count = phi i64 [ 0, %entry ], [ %sum, %loop ]\n");
    let mut reg = 0;
    let lhs = left.worker_value(&mut code, &mut reg);
    let rhs = right.worker_value(&mut code, &mut reg);
    writeln!(code, "  %matches = icmp {predicate} i64 {lhs}, {rhs}").unwrap();
    code.push_str("  %bit = zext i1 %matches to i64\n  %sum = add nuw i64 %count, %bit\n  %next = add nuw i64 %i, 1\n  %more = icmp ult i64 %next, %hi\n  br i1 %more, label %loop, label %done\ndone:\n  ret i64 %sum\n}\n");
    code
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
    let left = Word::verify(left, &spec, &mut captures)?;
    let right = Word::verify(right, &spec, &mut captures)?;
    if !left.varies() && !right.varies() {
        return None;
    }

    let name = format!(
        "@__vita_auto_range_count_{}",
        ir.globals.count_workers.len()
    );
    ir.globals
        .count_workers
        .push(worker(&name, captures.len(), &left, predicate, &right));
    let serial = ir.fresh_label();
    let validate = ir.fresh_label();
    let commit = ir.fresh_label();
    let joined = ir.fresh_label();
    ir.line(format!(
        "; auto-parallel range-count/v1 line {}",
        condition.span.line
    ));
    let start = ir.value(format!("load i64, ptr %slot.{}", spec.index));
    let end = match spec.end {
        Bound::Local(slot) => ir.value(format!("load i64, ptr %slot.{slot}")),
        Bound::Literal(value) => value.to_string(),
    };
    let nonempty = ir.value(format!("icmp ult i64 {start}, {end}"));
    let trip = ir.value(format!("sub i64 {end}, {start}"));
    let large = ir.value(format!("icmp uge i64 {trip}, {MIN_TRIP}"));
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
    left.range(&mut proof);
    right.range(&mut proof);
    let values = proof.values;
    let half = ir.value(format!("lshr i64 {trip}, 1"));
    let mid = ir.value(format!("add nuw i64 {start}, {half}"));
    let ctx = ir.primitive_slot(format!("[{} x i64]", 3 + values.len()));
    for (i, v) in [start, mid, end.clone()]
        .into_iter()
        .chain(values)
        .enumerate()
    {
        let ptr = ir.value(format!("getelementptr inbounds i64, ptr {ctx}, i64 {i}"));
        ir.line(format!("store i64 {v}, ptr {ptr}"));
    }
    let count = ir.value(format!(
        "call i64 @__vita_auto_count_pair(ptr {name}, ptr {ctx})"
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
