//! Replay the shared pointwise certificate on optimized Checked IR. GPU
//! results are staged in a heap buffer; the normal native checked loop is the
//! fallback. Commit uses the same managed-cell detach operations as lowering.
use super::{Emitter, Function, Program, Scalar, Statement, Type};
use std::collections::BTreeMap;
use std::fmt::Write;
use vita_core::{
    diagnostic::Span,
    gpu_pointwise::{Bound, InputKind, MIN_TRIP, Plan, Update},
};

pub type Site = (usize, Span);

pub struct Artifact {
    pub plan: Plan,
    pub amd: bool,
    pub image: Vec<u8>,
}

pub type Artifacts = BTreeMap<Site, Artifact>;

/// Enumerate candidate native loops. Emission replays each certificate; a
/// missing, duplicate or changed candidate always takes the CPU path.
pub fn candidates(program: &Program) -> BTreeMap<Site, Plan> {
    fn block(function: usize, body: &vita_core::ir::Block, plans: &mut BTreeMap<Site, Plan>) {
        for statement in &body.statements {
            match statement {
                Statement::While {
                    condition,
                    body,
                    span,
                } => {
                    if let Some(plan) = Plan::derive(condition, body) {
                        plans.insert((function, *span), plan);
                    }
                    block(function, body, plans);
                }
                Statement::For { body, .. }
                | Statement::Loop { body, .. }
                | Statement::Block(body) => block(function, body, plans),
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    block(function, then_block, plans);
                    block(function, else_block, plans);
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        block(function, &arm.body, plans);
                    }
                }
                _ => {}
            }
        }
    }
    let mut plans = BTreeMap::new();
    for (index, function) in program.functions.iter().enumerate() {
        block(index, &function.body, &mut plans);
    }
    plans
}

fn scalar_local(function: &Function, slot: usize, scalar: Scalar) -> Option<()> {
    let info = function.locals.get(slot)?;
    (info.drop.is_none() && matches!(info.ty, Type::Scalar(s) | Type::Cell(s) if s == scalar))
        .then_some(())
}

fn array_local(function: &Function, slot: usize, scalar: Option<Scalar>) -> Option<()> {
    let info = function.locals.get(slot)?;
    let Type::CellArray(element, _) = &info.ty else {
        return None;
    };
    if info.drop.is_some() || scalar.is_some_and(|scalar| **element != Type::Cell(scalar)) {
        return None;
    }
    Some(())
}

fn validate(function: &Function, plan: &Plan) -> Option<()> {
    scalar_local(function, plan.index, Scalar::Usize)?;
    array_local(function, plan.output, Some(plan.scalar))?;
    match plan.bound {
        Bound::Scalar(slot) => scalar_local(function, slot, Scalar::Usize)?,
        Bound::ArrayLength(slot) => array_local(function, slot, None)?,
        Bound::Literal(_) => {}
    }
    for input in &plan.inputs {
        match input.kind {
            InputKind::Element => array_local(function, input.slot, Some(input.scalar))?,
            InputKind::Broadcast => scalar_local(function, input.slot, input.scalar)?,
        }
    }
    Some(())
}

fn word(ir: &mut Emitter<'_, '_>, local: usize, bits: u32) -> String {
    if matches!(ir.function.locals[local].ty, Type::Scalar(_)) {
        ir.value(format!("load i{bits}, ptr %slot.{local}"))
    } else {
        let handle = ir.load_cell_handle(local);
        let pointer = ir.cell_pointer(&handle);
        ir.read_cell_data(&pointer, bits)
    }
}

fn ordinary(ir: &mut Emitter<'_, '_>, local: usize, fallback: &str) {
    if matches!(ir.function.locals[local].ty, Type::Scalar(_))
        || ir.dense_arrays.contains_key(&local)
    {
        return;
    }
    let handle = ir.load_cell_handle(local);
    let grant = ir.value(format!("extractvalue {{ptr,i1}} {handle}, 1"));
    let ready = ir.fresh_label();
    ir.conditional(&grant, fallback, &ready);
    ir.label(&ready);
}

struct Array {
    local: usize,
    map: Option<String>,
    length: String,
}

fn array(ir: &mut Emitter<'_, '_>, local: usize) -> Array {
    if let Some(dense) = ir.dense_arrays.get(&local) {
        Array {
            local,
            map: None,
            length: dense.values.len().to_string(),
        }
    } else {
        ir.globals.cells = true;
        ir.globals.cell_arrays = true;
        let handle = ir.load_cell_handle(local);
        let map = ir.cell_pointer(&handle);
        let length = ir.value(format!("call i64 @__vita_array_length(ptr {map})"));
        Array {
            local,
            map: Some(map),
            length,
        }
    }
}

impl Array {
    fn read(&self, ir: &mut Emitter<'_, '_>, at: &str, bits: u32) -> String {
        if let Some(map) = &self.map {
            ir.value(format!(
                "call i{bits} @__vita_array_read_i{bits}(ptr {map}, i64 {at})"
            ))
        } else {
            let address = ir.value(format!(
                "getelementptr i{bits}, ptr %slot.{}, i64 {at}",
                self.local
            ));
            ir.value(format!("load i{bits}, ptr {address}"))
        }
    }
    fn commit(&self, ir: &mut Emitter<'_, '_>, at: &str, bits: u32, value: &str, update: Update) {
        if self.map.is_some() {
            // The slot owns this map. Detach consumes that ownership and
            // returns its replacement just as an ordinary native update does.
            let handle = ir.load_cell_handle(self.local);
            let map = ir.cell_pointer(&handle);
            let data = ir.widen_cell_data(value.to_owned(), bits);
            let changed = match update {
                Update::Fresh => ir.write_map_scalar(&map, at, &data),
                Update::Ordinary => ir.detach_path(&map, &[at.to_owned()], &mut |ir, child| {
                    ir.value(format!(
                        "call ptr @__vita_cell_update_path(ptr {child}, i128 {data})"
                    ))
                }),
            };
            ir.store_cell(self.local, &changed);
        } else {
            let address = ir.value(format!(
                "getelementptr i{bits}, ptr %slot.{}, i64 {at}",
                self.local
            ));
            ir.line(format!("store i{bits} {value}, ptr {address}"));
        }
    }
}

enum Input {
    Element(Array),
    Broadcast(String),
}

/// Emit the optional GPU path and leave the emitter on the checked CPU path.
pub(super) fn emit(ir: &mut Emitter<'_, '_>, statement: &Statement) -> Option<String> {
    if !ir.globals.native_proofs || ir.worker.is_some() {
        return None;
    }
    let Statement::While {
        condition,
        body,
        span,
    } = statement
    else {
        return None;
    };
    let artifact = ir.globals.gpu_artifacts.get(&(ir.function_index, *span))?;
    let plan = artifact.plan.clone();
    if !plan.verify(condition, body) {
        return None;
    }
    validate(ir.function, &plan)?;
    let image_id = ir.globals.gpu_images.len();
    let amd = artifact.amd;
    ir.globals.gpu_images.push(artifact.image.clone());
    let image = format!("@.vita.gpu.image.{image_id}");
    let fallback = ir.fresh_label();
    let range = ir.fresh_label();
    let buffers = ir.fresh_label();
    let snapshot = ir.fresh_label();
    let joined = ir.fresh_label();
    ir.line("; gpu-pointwise/v1 native guarded device dispatch");
    ordinary(ir, plan.index, &fallback);
    ordinary(ir, plan.output, &fallback);
    let start = word(ir, plan.index, 64);
    let end = match plan.bound {
        Bound::Literal(value) => value.to_string(),
        Bound::Scalar(slot) => word(ir, slot, 64),
        Bound::ArrayLength(slot) => array(ir, slot).length,
    };
    let positive = ir.value(format!("icmp ult i64 {start}, {end}"));
    let count = ir.value(format!("sub i64 {end}, {start}"));
    let large = ir.value(format!("icmp uge i64 {count}, {MIN_TRIP}"));
    let possible = ir.value(format!("and i1 {positive}, {large}"));
    ir.conditional(&possible, &range, &fallback);
    ir.label(&range);
    let destination = array(ir, plan.output);
    let mut valid = ir.value(format!("icmp ule i64 {end}, {}", destination.length));
    let bits = plan.scalar.bits();
    let width = bits / 8;
    let mut inputs = Vec::new();
    for input in &plan.inputs {
        match input.kind {
            InputKind::Element => {
                let source = array(ir, input.slot);
                let fits = ir.value(format!("icmp ule i64 {end}, {}", source.length));
                valid = ir.value(format!("and i1 {valid}, {fits}"));
                inputs.push(Input::Element(source));
            }
            InputKind::Broadcast => inputs.push(Input::Broadcast(word(ir, input.slot, bits))),
        }
    }
    // The same checked count is used for every input and the staged output.
    // Guard multiplication before malloc or any pointer arithmetic.
    let per = (plan.inputs.len() + 1) * width as usize;
    let max_count = (i64::MAX as usize / per).min((u32::MAX as usize).saturating_mul(256));
    let sized = ir.value(format!("icmp ule i64 {count}, {max_count}"));
    let valid = ir.value(format!("and i1 {valid}, {sized}"));
    ir.conditional(&valid, &buffers, &fallback);
    ir.label(&buffers);
    let size = ir.value(format!("mul i64 {count}, {per}"));
    let staging = ir.value(format!("call ptr @malloc(i64 {size})"));
    let allocated = ir.value(format!("icmp ne ptr {staging}, null"));
    ir.conditional(&allocated, &snapshot, &fallback);
    ir.label(&snapshot);
    // One host loop snapshots all input values before launching. No output
    // cell or index can change until the driver returns a complete result.
    let sample = ir.fresh_label();
    let launch = ir.fresh_label();
    let prepared = ir.current_label.clone();
    ir.branch(&sample);
    ir.label(&sample);
    let next = format!("%gpu.sample.next.{sample}");
    let offset = ir.value(format!("phi i64 [0, %{prepared}], [{next}, %{sample}]"));
    let at = ir.value(format!("add i64 {start}, {offset}"));
    for (ordinal, input) in inputs.iter().enumerate() {
        let base = ir.value(format!("mul i64 {count}, {}", ordinal + 1));
        let storage_index = ir.value(format!("add i64 {base}, {offset}"));
        let address = ir.value(format!(
            "getelementptr i{bits}, ptr {staging}, i64 {storage_index}"
        ));
        let value = match input {
            Input::Element(source) => source.read(ir, &at, bits),
            Input::Broadcast(value) => value.clone(),
        };
        ir.line(format!("store i{bits} {value}, ptr {address}"));
    }
    ir.line(format!("{next} = add i64 {offset}, 1"));
    let more = ir.value(format!("icmp ult i64 {next}, {count}"));
    ir.conditional(&more, &sample, &launch);
    ir.label(&launch);
    let commit = ir.fresh_label();
    let discard = ir.fresh_label();
    let success = ir.value(format!("call i1 @__vita_gpu_dispatch(i1 {amd}, ptr {image}, i64 {count}, i64 {width}, i64 {}, ptr {staging})", plan.inputs.len()));
    ir.conditional(&success, &commit, &discard);
    ir.label(&discard);
    ir.line(format!("call void @free(ptr {staging})"));
    ir.branch(&fallback);
    ir.label(&commit);
    let write = ir.fresh_label();
    let complete = ir.fresh_label();
    let predecessor = ir.current_label.clone();
    ir.branch(&write);
    ir.label(&write);
    let next = format!("%gpu.commit.next.{write}");
    let offset = ir.value(format!("phi i64 [0, %{predecessor}], [{next}, %{write}]"));
    let at = ir.value(format!("add i64 {start}, {offset}"));
    let address = ir.value(format!(
        "getelementptr i{bits}, ptr {staging}, i64 {offset}"
    ));
    let value = ir.value(format!("load i{bits}, ptr {address}"));
    destination.commit(ir, &at, bits, &value, plan.update);
    ir.line(format!("{next} = add i64 {offset}, 1"));
    let more = ir.value(format!("icmp ult i64 {next}, {count}"));
    ir.conditional(&more, &write, &complete);
    ir.label(&complete);
    ir.line(format!("call void @free(ptr {staging})"));
    // The ordinary induction write is only published after every output.
    if matches!(ir.function.locals[plan.index].ty, Type::Scalar(_)) {
        ir.line(format!("store i64 {end}, ptr %slot.{}", plan.index));
    } else {
        let handle = ir.load_cell_handle(plan.index);
        let cell = ir.cell_pointer(&handle);
        let data = ir.widen_cell_data(end, 64);
        let updated = ir.value(format!(
            "call ptr @__vita_cell_update(ptr {cell}, i1 false, i128 {data})"
        ));
        ir.store_cell(plan.index, &updated);
    }
    ir.branch(&joined);
    ir.label(&fallback);
    Some(joined)
}

pub(super) fn emit_runtime(output: &mut String) {
    // The driver ABI symbols are resolved dynamically by the hosted LLVM
    // adapter. No user executable depends on a CUDA or HIP SDK at link time.
    let cuda = [
        "cuInit",
        "cuDeviceGet",
        "cuCtxCreate_v2",
        "cuCtxDestroy_v2",
        "cuModuleLoadData",
        "cuModuleUnload",
        "cuModuleGetFunction",
        "cuMemAlloc_v2",
        "cuMemFree_v2",
        "cuMemcpyHtoD_v2",
        "cuMemcpyDtoH_v2",
        "cuLaunchKernel",
        "cuCtxSynchronize",
    ];
    let hip = [
        "hipInit",
        "hipSetDevice",
        "hipGetDevice",
        "hipSetDevice",
        "hipModuleLoadData",
        "hipModuleUnload",
        "hipModuleGetFunction",
        "hipMalloc",
        "hipFree",
        "hipMemcpy",
        "hipMemcpy",
        "hipModuleLaunchKernel",
        "hipDeviceSynchronize",
    ];
    for (vendor, symbols) in [("cuda", cuda), ("hip", hip)] {
        let mut pointers = Vec::new();
        for (index, name) in symbols.into_iter().enumerate() {
            let label = format!("@.vita.gpu.{vendor}.symbol.{index}");
            writeln!(
                output,
                "{label} = private constant [{} x i8] c\"{}\"",
                name.len() + 1,
                super::encode_text(name)
            )
            .unwrap();
            pointers.push(format!("ptr {label}"));
        }
        writeln!(
            output,
            "@.vita.gpu.{vendor}.symbols = private constant [13 x ptr] [{}]",
            pointers.join(", ")
        )
        .unwrap();
    }
    for (index, name) in [
        "libcuda.so.1",
        "libamdhip64.so.7",
        "libamdhip64.so.6",
        "libamdhip64.so.5",
        "libamdhip64.so",
        "vita_kernel",
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            output,
            "@.vita.gpu.name.{index} = private constant [{} x i8] c\"{}\"",
            name.len() + 1,
            super::encode_text(name)
        )
        .unwrap();
    }
    output.push_str(include_str!("gpu_dispatch.ll"));
}
