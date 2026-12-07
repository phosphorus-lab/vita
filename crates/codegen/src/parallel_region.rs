//! Outline verified Checked IR through the normal emitter. Workers update
//! shadows, so a failed check or partial launch can replay the source loop.
use super::{
    Block, Emitter, Expression, ExpressionKind, Statement, dense_array, leaf_scan,
    loop_effects::{self, Effects},
    ty,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const GRAIN: usize = 4096;

pub(super) struct Worker {
    guarded: BTreeSet<usize>,
    journals: BTreeSet<usize>,
    direct_slot: Option<usize>,
}

impl Worker {
    pub fn direct(&self, local: usize) -> bool {
        self.direct_slot == Some(local)
    }

    pub fn journals(&self, local: usize) -> bool {
        self.journals.contains(&local)
    }
    pub fn claims(&self, local: usize) -> bool {
        self.guarded.contains(&local)
    }
}

// Each destination gets an aligned snapshot. Dynamic partitions also get one
// atomic owner byte per element. Owner zero is unclaimed, 1..=8 name chunks.
struct Shadow {
    slot: usize,
    offset: usize,
    bytes: usize,
    owners: usize,
}

fn copy(ir: &mut Emitter<'_, '_>, dst: &str, src: &str, bytes: usize) {
    ir.line(format!(
        "call void @llvm.memcpy.p0.p0.i32(ptr {dst}, ptr {src}, i32 {bytes}, i1 false)"
    ));
}

pub(super) fn emit_while(
    ir: &mut Emitter<'_, '_>,
    cond: &Expression,
    body: &Block,
) -> Option<String> {
    if !ir.globals.auto_parallel {
        return None;
    }
    let (index, bound) = loop_effects::induction(cond, body)?;
    let statements = &body.statements[..body.statements.len() - 1];
    let effects = Effects::verify(ir, index, &body.locals, statements)?;
    let start = ir.value(format!("load i64, ptr %slot.{index}"));
    let end = ir.expression(bound)?;
    Some(dispatch(ir, index, &start, &end, statements, effects))
}

pub(super) fn emit_for(
    ir: &mut Emitter<'_, '_>,
    index: usize,
    start: &str,
    end: &str,
    body: &Block,
) -> Option<String> {
    if !ir.globals.auto_parallel || body.returns {
        return None;
    }
    let effects = Effects::verify(ir, index, &body.locals, &body.statements)?;
    Some(dispatch(ir, index, start, end, &body.statements, effects))
}

/// A direct destination is private frame storage. The single store writes
/// the induction element, and its value depends only on immutable scalars.
/// Replaying it after a partial launch therefore writes the same bits.
#[derive(Debug, PartialEq, Eq)]
struct DirectOutput {
    slot: usize,
    length: usize,
}

impl DirectOutput {
    fn derive(
        ir: &Emitter<'_, '_>,
        index: usize,
        statements: &[Statement],
        effects: &Effects,
    ) -> Option<Self> {
        let [statement] = statements else {
            return None;
        };
        let (slot, at, value) = leaf_scan::plain_store(statement)?;
        let array = ir.dense_arrays.get(&slot)?;
        if effects.arrays.len() != 1
            || effects.arrays.get(&slot)?.indirect
            || dense_array::word_local(at) != Some(index)
            || !invariant_value(value)
        {
            return None;
        }
        Some(Self {
            slot,
            length: array.values.len(),
        })
    }

    fn verify(
        &self,
        ir: &Emitter<'_, '_>,
        index: usize,
        statements: &[Statement],
        effects: &Effects,
    ) -> bool {
        Self::derive(ir, index, statements, effects).as_ref() == Some(self)
    }
}

fn invariant_value(value: &Expression) -> bool {
    match &value.kind {
        ExpressionKind::Integer(_) | ExpressionKind::Boolean(_) | ExpressionKind::Local(_) => true,
        ExpressionKind::CellRead(cell) => matches!(cell.kind, ExpressionKind::Local(_)),
        _ => false,
    }
}

fn dispatch(
    ir: &mut Emitter<'_, '_>,
    index: usize,
    start: &str,
    end: &str,
    statements: &[Statement],
    effects: Effects,
) -> String {
    let name = format!(
        "@__vita_independent_loop_{}",
        ir.globals.count_workers.len()
    );
    let direct = DirectOutput::derive(ir, index, statements, &effects);
    let direct = direct.filter(|plan| plan.verify(ir, index, statements, &effects));
    let mut bytes = 0usize;
    let mut shadows = Vec::new();
    for (&slot, access) in &effects.arrays {
        if access.write
            && !direct.as_ref().is_some_and(|plan| plan.slot == slot)
            && let Some(a) = ir.dense_arrays.get(&slot)
        {
            let size = a.values.len() * a.storage_bits() as usize / 8;
            let owners = if access.indirect { a.values.len() } else { 0 };
            bytes = bytes.next_multiple_of(8);
            shadows.push(Shadow {
                slot,
                offset: bytes,
                bytes: size,
                owners,
            });
            bytes += size + owners;
        }
    }
    let managed: Vec<_> = effects
        .arrays
        .iter()
        .filter(|(slot, a)| a.write && !ir.dense_arrays.contains_key(slot))
        .map(|(&slot, _)| slot)
        .collect();
    ir.globals.parallel_journals |= !managed.is_empty();
    let slots: Vec<_> = effects
        .captures
        .iter()
        .chain(effects.arrays.keys())
        .copied()
        .collect();
    let worker = outline(
        ir,
        &name,
        index,
        statements,
        &effects,
        &shadows,
        (&slots, direct.as_ref()),
    );
    ir.globals.count_workers.push(format!(
        "{name}.grain = internal global i64 0, align 8\n{worker}"
    ));
    let serial = ir.fresh_label();
    let allocate = ir.fresh_label();
    let setup = ir.fresh_label();
    let commit = ir.fresh_label();
    let discard = ir.fresh_label();
    let joined = ir.fresh_label();
    ir.line("; auto-parallel independent-effects/v1");
    let nonempty = ir.value(format!("icmp ult i64 {start}, {end}"));
    let trip = ir.value(format!("sub i64 {end}, {start}"));
    let large = ir.value(format!("icmp uge i64 {trip}, {}", 2 * GRAIN));
    let candidate = ir.value(format!("and i1 {nonempty}, {large}"));
    ir.conditional(&candidate, &allocate, &serial);
    ir.label(&allocate);
    if let Some(plan) = &direct {
        ir.line("; direct dense output/v1");
        let contained = ir.value(format!("icmp ule i64 {end}, {}", plan.length));
        let ready = ir.fresh_label();
        ir.conditional(&contained, &ready, &serial);
        ir.label(&ready);
    }
    let mut lengths = Vec::new();
    for slot in &managed {
        let handle = ir.value(format!("load {{ptr,i1}}, ptr %slot.{slot}"));
        let granted = ir.value(format!("extractvalue {{ptr,i1}} {handle}, 1"));
        let ordinary = ir.fresh_label();
        ir.conditional(&granted, &serial, &ordinary);
        ir.label(&ordinary);
        let map = ir.cell_pointer(&handle);
        let len = ir.value(format!("call i64 @__vita_array_length(ptr {map})"));
        // Skip full-map staging when the loop visits only a small fraction.
        let quarter = ir.value(format!("lshr i64 {len}, 2"));
        let fits = ir.value(format!("icmp ule i64 {quarter}, {trip}"));
        let eligible = ir.fresh_label();
        ir.conditional(&fits, &eligible, &serial);
        ir.label(&eligible);
        lengths.push(len);
    }
    let mut journals: Vec<super::parallel_map::Journal> = Vec::new();
    let mut allocations = Vec::new();
    let scratch = if bytes == 0 {
        "null".to_string()
    } else {
        let scratch = ir.value(format!("call ptr @malloc(i64 {bytes})"));
        let ok = ir.value(format!("icmp ne ptr {scratch}, null"));
        ir.conditional(&ok, &setup, &serial);
        ir.label(&setup);
        allocations.push(scratch.clone());
        scratch
    };
    for (slot, len) in managed.into_iter().zip(lengths) {
        let journal = super::parallel_map::Journal::allocate(ir, slot, len);
        let allocated = ir.fresh_label();
        let cleanup = ir.fresh_label();
        let ok = ir.value(format!("icmp ne ptr {}, null", journal.rows));
        ir.conditional(&ok, &allocated, &cleanup);
        ir.label(&cleanup);
        free(ir, &allocations);
        ir.branch(&serial);
        ir.label(&allocated);
        allocations.push(journal.rows.clone());
        journals.push(journal);
    }
    let mut pointers = BTreeMap::new();
    for s in &shadows {
        let ptr = ir.value(format!("getelementptr i8, ptr {scratch}, i64 {}", s.offset));
        copy(ir, &ptr, &format!("%slot.{}", s.slot), s.bytes);
        if s.owners > 0 {
            let owners = ir.value(format!("getelementptr i8, ptr {ptr}, i64 {}", s.bytes));
            ir.line(format!(
                "call void @llvm.memset.p0.i32(ptr {owners}, i8 0, i32 {}, i1 false)",
                s.owners
            ));
        }
        pointers.insert(s.slot, ptr);
    }
    let ctx = ir.primitive_slot(format!("[{} x i64]", 9 + slots.len() + journals.len()));
    for (i, slot) in slots.iter().enumerate() {
        let ptr = pointers
            .get(slot)
            .cloned()
            .unwrap_or_else(|| format!("%slot.{slot}"));
        let field = ir.value(format!("getelementptr i64, ptr {ctx}, i64 {}", i + 9));
        ir.line(format!("store ptr {ptr}, ptr {field}"));
    }
    for (i, j) in journals.iter().enumerate() {
        let field = ir.value(format!(
            "getelementptr i64, ptr {ctx}, i64 {}",
            slots.len() + 9 + i
        ));
        ir.line(format!("store ptr {}, ptr {field}", j.rows));
    }
    let capacity = ir.value(format!("udiv i64 {trip}, {GRAIN}"));
    let result = ir.value(format!("call i64 @__vita_auto_count_chunks(ptr {name}.grain, ptr {name}, ptr {ctx}, i64 {start}, i64 {end}, i64 {capacity})"));
    let success = ir.value(format!("icmp eq i64 {result}, 0"));
    ir.conditional(&success, &commit, &discard);
    ir.label(&discard);
    free(ir, &allocations);
    ir.branch(&serial);
    ir.label(&commit);
    if direct.is_none() {
        ir.line("; commit independent-effects/v1");
    }
    for j in journals {
        j.commit(ir);
    }
    for s in shadows {
        copy(
            ir,
            &format!("%slot.{}", s.slot),
            &pointers[&s.slot],
            s.bytes,
        );
    }
    free(ir, &allocations);
    ir.line(format!("store i64 {end}, ptr %slot.{index}"));
    ir.branch(&joined);
    ir.label(&serial);
    joined
}

fn free(ir: &mut Emitter<'_, '_>, allocations: &[String]) {
    for ptr in allocations {
        ir.line(format!("call void @free(ptr {ptr})"));
    }
}

fn outline(
    parent: &mut Emitter<'_, '_>,
    name: &str,
    index: usize,
    statements: &[Statement],
    effects: &Effects,
    shadows: &[Shadow],
    destination: (&[usize], Option<&DirectOutput>),
) -> String {
    let (slots, direct) = destination;
    let mut ir = Emitter::new(
        parent.program,
        parent.function,
        parent.globals,
        parent.symbols,
    );
    std::mem::swap(&mut parent.dense_arrays, &mut ir.dense_arrays);
    ir.worker = Some(Worker {
        direct_slot: direct.map(|plan| plan.slot),
        guarded: effects
            .arrays
            .iter()
            .filter(|(_, a)| a.write && a.indirect)
            .map(|(&slot, _)| slot)
            .collect(),
        journals: effects
            .arrays
            .iter()
            .filter(|(slot, a)| a.write && !ir.dense_arrays.contains_key(slot))
            .map(|(&slot, _)| slot)
            .collect(),
    });
    writeln!(
        ir.output,
        "define internal i64 {name}(ptr %ctx, i64 %chunk) {{"
    )
    .unwrap();
    ir.label("entry");
    for (n, slot) in slots.iter().enumerate() {
        let field = ir.value(format!("getelementptr i64, ptr %ctx, i64 {}", n + 9));
        ir.line(format!("%slot.{slot} = load ptr, ptr {field}"));
    }
    let journals = ir.worker.as_ref().unwrap().journals.clone();
    for (i, slot) in journals.iter().enumerate() {
        let field = ir.value(format!(
            "getelementptr i64, ptr %ctx, i64 {}",
            slots.len() + 9 + i
        ));
        ir.line(format!("%rows.{slot} = load ptr, ptr {field}"));
    }
    for s in shadows.iter().filter(|s| s.owners > 0) {
        ir.line(format!(
            "%owners.{} = getelementptr i8, ptr %slot.{}, i64 {}",
            s.slot, s.slot, s.bytes
        ));
    }
    ir.line("%chunk.byte = trunc i64 %chunk to i8");
    ir.line("%owner = add nuw i8 %chunk.byte, 1");
    for &slot in effects.locals.iter().chain(std::iter::once(&index)) {
        ir.line(format!(
            "%slot.{slot} = alloca {}",
            ty(&ir.function.locals[slot].ty)
        ));
    }
    let lo = ir.value("getelementptr i64, ptr %ctx, i64 %chunk");
    let hi = ir.value(format!("getelementptr i64, ptr {lo}, i64 1"));
    let first = ir.value(format!("load i64, ptr {lo}"));
    let end = ir.value(format!("load i64, ptr {hi}"));
    ir.line(format!("store i64 {first}, ptr %slot.{index}"));
    ir.branch("iteration");
    ir.label("iteration");
    for s in statements {
        ir.statement(s);
    }
    let i = ir.value(format!("load i64, ptr %slot.{index}"));
    let next = ir.value(format!("add nuw i64 {i}, 1"));
    ir.line(format!("store i64 {next}, ptr %slot.{index}"));
    let more = ir.value(format!("icmp ult i64 {next}, {end}"));
    ir.conditional(&more, "iteration", "done");
    ir.label("done");
    ir.line("ret i64 0");
    ir.label("retry");
    ir.line("ret i64 1");
    ir.output.push_str("}\n");
    std::mem::swap(&mut parent.dense_arrays, &mut ir.dense_arrays);
    ir.output
}

pub(super) fn claim(ir: &mut Emitter<'_, '_>, local: usize, at: &str) {
    if !ir.worker.as_ref().is_some_and(|w| w.claims(local)) {
        return;
    }
    let owner = ir.value(format!("getelementptr i8, ptr %owners.{local}, i64 {at}"));
    claim_byte(ir, &owner);
}

pub(super) fn claim_byte(ir: &mut Emitter<'_, '_>, owner: &str) {
    let claim = ir.value(format!(
        "cmpxchg ptr {owner}, i8 0, i8 %owner monotonic monotonic"
    ));
    let old = ir.value(format!("extractvalue {{ i8, i1 }} {claim}, 0"));
    let acquired = ir.value(format!("extractvalue {{ i8, i1 }} {claim}, 1"));
    let mine = ir.value(format!("icmp eq i8 {old}, %owner"));
    let ok = ir.value(format!("or i1 {mine}, {acquired}"));
    let proceed = ir.fresh_label();
    ir.conditional(&ok, &proceed, "retry");
    ir.label(&proceed);
}

/// The caller owns the managed handle until join. Reading the raw payload
/// avoids the reference-count updates used by ordinary cell expressions.
pub(super) fn borrowed_read(ir: &mut Emitter<'_, '_>, cell: &Expression) -> Option<String> {
    if let super::ExpressionKind::Local(slot) = cell.kind {
        let handle = ir.value(format!("load {{ptr,i1}}, ptr %slot.{slot}"));
        let ptr = ir.cell_pointer(&handle);
        let super::Type::Cell(scalar) = cell.ty else {
            unreachable!("verified scalar cell")
        };
        return Some(ir.read_cell_data(&ptr, scalar.bits()));
    }
    if cell.ty != super::Type::Cell(super::PACKED_I32) {
        return None;
    }
    let (slot, _, index) = dense_array::direct_read(cell)?;
    if ir.worker.as_ref()?.journals(slot) {
        return super::parallel_map::read(ir, slot, index);
    }
    let handle = ir.value(format!("load {{ptr,i1}}, ptr %slot.{slot}"));
    let map = ir.cell_pointer(&handle);
    let at = ir.expression(index)?;
    ir.check_array_index(&map, &at, index.span);
    Some(ir.value(format!(
        "call i32 @__vita_array_read_i32(ptr {map}, i64 {at})"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Function, Globals, PACKED_I32, Scalar, Span, Type};
    use vita_core::ir::{CellProjection, Local, Program};

    #[test]
    fn direct_output_verifier_rejects_forged_extent_and_induction() {
        let word = Type::Scalar(Scalar::Usize);
        let integer = Type::Scalar(PACKED_I32);
        let cell = Type::Cell(PACKED_I32);
        let array = Type::CellArray(Box::new(cell.clone()), Some(2));
        let span = Span::new(1, 1);
        let expr = |ty, kind| Expression { ty, kind, span };
        let element = || {
            expr(
                cell.clone(),
                ExpressionKind::CellNew(Box::new(expr(
                    integer.clone(),
                    ExpressionKind::Integer(5),
                ))),
            )
        };
        let write = |at| Statement::CellPathRebind {
            local: 0,
            path: vec![CellProjection::Index(Box::new(at))],
            value: element(),
            shared: false,
            dynamic_shape_depth: 0,
            span,
        };
        let local = |ty| Local {
            name: String::new(),
            ty,
            mutable: true,
            drop: None,
        };
        let program = Program {
            source_files: Vec::new(),
            structs: Vec::new(),
            entry: 0,
            functions: vec![Function {
                name: "main".into(),
                parameters: Vec::new(),
                receiver: false,
                result: Type::Unit,
                locals: vec![local(array.clone()), local(word.clone())],
                body: Block {
                    statements: vec![Statement::Initialize {
                        local: 0,
                        value: expr(
                            array,
                            ExpressionKind::CellArrayNew(vec![element(), element()]),
                        ),
                    }],
                    locals: Vec::new(),
                    returns: false,
                },
            }],
        };
        let mut globals = Globals::default();
        let function = &program.functions[0];
        let mut emitter = Emitter::new(&program, function, &mut globals, &[]);
        emitter.dense_arrays = dense_array::frame_arrays(function, true, true);
        let store = write(expr(word.clone(), ExpressionKind::Local(1)));
        let effects = Effects::verify(&emitter, 1, &[], std::slice::from_ref(&store)).unwrap();
        let mut plan =
            DirectOutput::derive(&emitter, 1, std::slice::from_ref(&store), &effects).unwrap();
        assert!(plan.verify(&emitter, 1, std::slice::from_ref(&store), &effects));
        plan.length += 1;
        assert!(!plan.verify(&emitter, 1, std::slice::from_ref(&store), &effects));
        plan.length -= 1;
        let repeated = write(expr(word, ExpressionKind::Integer(0)));
        assert!(!plan.verify(&emitter, 1, &[repeated], &effects));
    }
}
