//! Outline verified Checked IR through the normal emitter. Workers update
//! shadows, so a failed check or partial launch can replay the source loop.
use super::{
    Block, Emitter, Expression, Statement, dense_array,
    loop_effects::{self, Effects},
    ty,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const GRAIN: usize = 4096;

pub(super) struct Worker {
    guarded: BTreeSet<usize>,
    journals: BTreeSet<usize>,
}

impl Worker {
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
    let mut bytes = 0usize;
    let mut shadows = Vec::new();
    for (&slot, access) in &effects.arrays {
        if access.write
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
    let worker = outline(ir, &name, index, statements, &effects, &shadows, &slots);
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
    ir.line("; commit independent-effects/v1");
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
    slots: &[usize],
) -> String {
    let mut ir = Emitter::new(
        parent.program,
        parent.function,
        parent.globals,
        parent.symbols,
    );
    std::mem::swap(&mut parent.dense_arrays, &mut ir.dense_arrays);
    ir.worker = Some(Worker {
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
