mod aggregate;
mod auto_parallel;
pub mod bootstrap;
mod bootstrap_sync;
mod borrowed_load;
pub use bootstrap_sync::interpreter_ir as sync_interpreter_ir;
mod buffer;
mod compact_boundary;
mod dense_array;
mod dense_count;
mod dense_loops;
mod dense_stride;
mod dominated_bounds;
mod leaf_scan;
mod loop_effects;
mod managed_borrow;
mod parallel_map;
mod parallel_region;
mod path_reuse;
pub mod process;
pub use buffer::ffi_object_ir;
pub mod gpu_pointwise;
mod host;
mod host_services;
pub mod network;
pub use host_services::host_services_object_ir;
mod octets;
mod primitives;
mod row_layout;
mod scalars;
mod sparse_copy;
mod sync;
mod time;
#[cfg(test)]
mod units_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use vita_core::diagnostic::{FailureKind, Span};
use vita_core::ir::{
    Binary, Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, Program,
    ReceiverCallee, Scalar, Statement, StorageOp, Type,
};

pub const TARGET: &str = "x86_64-unknown-linux-gnu";
/// Freestanding target: no libc, no `main`; the platform supplies two hooks.
pub const FREESTANDING_TARGET: &str = "x86_64-unknown-none-elf";

const FREESTANDING_RUNTIME: &str = r#"
declare void @vita_platform_write(ptr, i64)
declare void @vita_platform_fail(ptr, i64) noreturn

define internal void @__vita_fail(ptr %message, i64 %length) noreturn {
entry:
  call void @vita_platform_fail(ptr %message, i64 %length)
  unreachable
}

define internal void @__vita_print_bool(i1 %value) {
entry:
  %text = select i1 %value, ptr @.vita.true, ptr @.vita.false
  %length = select i1 %value, i64 4, i64 5
  call void @vita_platform_write(ptr %text, i64 %length)
  ret void
}

define internal void @__vita_print_integer(i64 %value, i1 %signed) {
entry:
  %buffer = alloca [24 x i8]
  %negative.raw = icmp slt i64 %value, 0
  %negative = and i1 %signed, %negative.raw
  %flipped = sub i64 0, %value
  %magnitude = select i1 %negative, i64 %flipped, i64 %value
  br label %digit
digit:
  %position = phi i64 [ 23, %entry ], [ %next, %digit ]
  %rest = phi i64 [ %magnitude, %entry ], [ %quotient, %digit ]
  %next = sub i64 %position, 1
  %quotient = udiv i64 %rest, 10
  %remainder = urem i64 %rest, 10
  %narrow = trunc i64 %remainder to i8
  %character = add i8 %narrow, 48
  %slot = getelementptr inbounds [24 x i8], ptr %buffer, i64 0, i64 %next
  store i8 %character, ptr %slot
  %more = icmp ne i64 %quotient, 0
  br i1 %more, label %digit, label %sign
sign:
  %minus.position = sub i64 %next, 1
  %start = select i1 %negative, i64 %minus.position, i64 %next
  %minus.slot = getelementptr inbounds [24 x i8], ptr %buffer, i64 0, i64 %minus.position
  br i1 %negative, label %minus, label %write
minus:
  store i8 45, ptr %minus.slot
  br label %write
write:
  %first = getelementptr inbounds [24 x i8], ptr %buffer, i64 0, i64 %start
  %length = sub i64 23, %start
  call void @vita_platform_write(ptr %first, i64 %length)
  ret void
}

@.vita.true = private unnamed_addr constant [4 x i8] c"true"
@.vita.false = private unnamed_addr constant [5 x i8] c"false"
"#;

const CELL_RUNTIME: &str = include_str!("cell_abi.ll");

const CELL_ARRAY_RUNTIME: &str = include_str!("cell_map.ll");
const PACKED_I32: Scalar = Scalar::Integer {
    bits: 32,
    signed: true,
};
const PACKED_ARRAY_RUNTIME: &str = include_str!("packed_array.ll");
const TEXT_STORAGE: &str = include_str!("text.ll");

/// Target and optional native optimization choices.
#[derive(Clone, Copy)]
pub struct LoweringOptions {
    pub freestanding: bool,
    pub auto_parallel: bool,
    pub native_proofs: bool,
}

impl Default for LoweringOptions {
    fn default() -> Self {
        Self {
            freestanding: false,
            auto_parallel: false,
            native_proofs: true,
        }
    }
}

pub fn emit(program: &Program) -> String {
    emit_for(program, false)
}

/// Emits LLVM IR for the hosted (libc) or freestanding (platform hook) target.
pub fn emit_for(program: &Program, freestanding: bool) -> String {
    emit_with_options(program, freestanding, false)
}

pub fn emit_with_options(program: &Program, freestanding: bool, auto_parallel: bool) -> String {
    emit_with_lowering_options(
        program,
        LoweringOptions {
            freestanding,
            auto_parallel,
            ..LoweringOptions::default()
        },
    )
}

pub fn emit_with_lowering_options(program: &Program, options: LoweringOptions) -> String {
    emit_with_gpu_artifacts(program, options, gpu_pointwise::Artifacts::new())
}

pub fn emit_with_gpu_artifacts(
    program: &Program,
    options: LoweringOptions,
    artifacts: gpu_pointwise::Artifacts,
) -> String {
    let symbols: Vec<_> = (0..program.functions.len())
        .map(|index| format!("@__vita_function_{index}"))
        .collect();
    emit_module(
        program,
        &symbols,
        0..program.functions.len(),
        true,
        None,
        options,
        artifacts,
    )
}

/// Emits one hosted LLVM module per planet with an instantiated function.
/// The entry planet also defines the hosted entry wrapper and process state.
///
/// `owners` and `function_keys` are indexed by Checked IR function. The caller
/// supplies a stable key for each function that is unique within its owner.
pub fn emit_units(
    program: &Program,
    owners: &[String],
    function_keys: &[String],
) -> BTreeMap<String, String> {
    emit_units_with_options(program, owners, function_keys, false)
}

pub fn emit_units_with_options(
    program: &Program,
    owners: &[String],
    function_keys: &[String],
    auto_parallel: bool,
) -> BTreeMap<String, String> {
    emit_units_with_lowering_options(
        program,
        owners,
        function_keys,
        LoweringOptions {
            auto_parallel,
            ..LoweringOptions::default()
        },
    )
}

pub fn emit_units_with_lowering_options(
    program: &Program,
    owners: &[String],
    function_keys: &[String],
    options: LoweringOptions,
) -> BTreeMap<String, String> {
    let options = LoweringOptions {
        freestanding: false,
        ..options
    };
    let symbols = planet_symbols(program, owners, function_keys);
    let mut units = BTreeMap::<_, Vec<_>>::new();
    for (index, owner) in owners.iter().enumerate() {
        units.entry(owner).or_default().push(index);
    }
    units
        .into_iter()
        .map(|(owner, mut indices)| {
            indices.sort_unstable_by_key(|&index| &symbols[index]);
            let output = emit_module(
                program,
                &symbols,
                indices,
                owner == &owners[program.entry],
                Some((owner, owners)),
                options,
                gpu_pointwise::Artifacts::new(),
            );
            (owner.clone(), output)
        })
        .collect()
}

/// Emits a hosted library planet's LLVM module. The checked program's entry
/// selects the library owner and serves only to drive checking.
pub fn emit_library_unit(
    program: &Program,
    owners: &[String],
    function_keys: &[String],
) -> (String, String) {
    emit_library_unit_with_options(program, owners, function_keys, LoweringOptions::default())
}

pub fn emit_library_unit_with_options(
    program: &Program,
    owners: &[String],
    function_keys: &[String],
    options: LoweringOptions,
) -> (String, String) {
    let options = LoweringOptions {
        freestanding: false,
        auto_parallel: false,
        ..options
    };
    let symbols = planet_symbols(program, owners, function_keys);
    let owner = &owners[program.entry];
    let mut indices: Vec<_> = (0..owners.len())
        .filter(|&index| index != program.entry && &owners[index] == owner)
        .collect();
    indices.sort_unstable_by_key(|&index| &symbols[index]);
    let output = emit_module(
        program,
        &symbols,
        indices,
        false,
        Some((owner, owners)),
        options,
        gpu_pointwise::Artifacts::new(),
    );
    (owner.clone(), output)
}

fn planet_symbols(program: &Program, owners: &[String], function_keys: &[String]) -> Vec<String> {
    assert_eq!(program.functions.len(), owners.len());
    assert_eq!(program.functions.len(), function_keys.len());
    let symbols: Vec<_> = owners
        .iter()
        .zip(function_keys)
        .map(|(owner, key)| {
            format!(
                "@__vita_planet_{}_{}",
                symbol_component(owner),
                symbol_component(key)
            )
        })
        .collect();
    assert_eq!(symbols.iter().collect::<BTreeSet<_>>().len(), symbols.len());
    symbols
}

fn symbol_component(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len() * 2);
    for byte in name.bytes() {
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn declare_checked_arithmetic(output: &mut String) {
    for bits in [8, 16, 32, 64, 128] {
        for operation in ["sadd", "uadd", "ssub", "usub", "smul", "umul"] {
            writeln!(output, "declare {{ i{bits}, i1 }} @llvm.{operation}.with.overflow.i{bits}(i{bits}, i{bits})").unwrap();
        }
    }
}

fn emit_module(
    program: &Program,
    symbols: &[String],
    indices: impl IntoIterator<Item = usize>,
    has_entry: bool,
    unit: Option<(&str, &[String])>,
    options: LoweringOptions,
    gpu_artifacts: gpu_pointwise::Artifacts,
) -> String {
    let LoweringOptions {
        freestanding,
        auto_parallel,
        native_proofs,
    } = options;
    let indices: Vec<_> = indices.into_iter().collect();
    let included = indices.iter().copied().collect();
    let (record_borrows, managed_borrows) = if native_proofs {
        (
            aggregate::infer_borrows(program, &included),
            managed_borrow::infer(program, &included),
        )
    } else {
        (
            aggregate::Borrows::default(),
            managed_borrow::Summaries::default(),
        )
    };
    let isolated = unit.is_none()
        || has_entry
            && unit.is_some_and(|(_, owners)| compact_boundary::entry_is_isolated(program, owners));
    let mut globals = Globals {
        freestanding,
        gpu_artifacts: if freestanding {
            gpu_pointwise::Artifacts::new()
        } else {
            gpu_artifacts
        },
        auto_parallel: auto_parallel && !freestanding,
        native_proofs,
        recursive: if freestanding {
            Vec::new()
        } else {
            compact_boundary::recursive_functions(program)
        },
        extended_packed: isolated,
        written_rows: if isolated && native_proofs {
            row_layout::written_rows(program)
        } else {
            BTreeMap::new()
        },
        // Older split objects only understand separately allocated maps and
        // leaves. New representations are safe if managed values stay here.
        compact_aggregates: native_proofs && !freestanding && isolated,
        record_borrows,
        managed_borrows,
        split_functions: unit.is_some().then_some(included),
        ..Globals::default()
    };
    let mut bodies = String::new();
    for index in indices {
        let function = &program.functions[index];
        let mut emitter = Emitter::new(program, function, &mut globals, symbols);
        emitter.dense_arrays =
            dense_array::frame_arrays(function, has_entry && index == program.entry, native_proofs);
        if native_proofs {
            emitter.records =
                aggregate::frame_records(function, &emitter.globals.record_borrows, None);
        }
        bodies.push_str(&emitter.function(index, unit.is_some()));
    }
    let mut emitted = BTreeSet::new();
    while let Some(index) = globals.borrowed_records.pop_first() {
        if !emitted.insert(index) {
            continue;
        }
        let local = globals.record_borrows.get(&index).unwrap().local;
        let function = &program.functions[index];
        let mut emitter = Emitter::new(program, function, &mut globals, symbols);
        emitter.record_parameter = Some(local);
        emitter.records =
            aggregate::frame_records(function, &emitter.globals.record_borrows, Some(local));
        emitter.dense_arrays = dense_array::frame_arrays(function, false, native_proofs);
        bodies.push_str(&emitter.function(index, false));
    }
    if has_entry {
        bodies.push_str(&entry(
            program,
            &mut globals,
            &symbols[program.entry],
            unit.is_some(),
        ));
    }
    let mut output = format!(
        "target triple = \"{}\"\n\n",
        if freestanding {
            FREESTANDING_TARGET
        } else {
            TARGET
        }
    );
    // Dense initializers fit in 64 KiB. The inline variants keep freestanding
    // objects independent of libc even when the backend lowers a large copy.
    let inline = if freestanding { ".inline" } else { "" };
    writeln!(
        output,
        "declare void @llvm.memset{inline}.p0.i32(ptr, i8, i32, i1)"
    )
    .unwrap();
    writeln!(
        output,
        "declare void @llvm.memcpy{inline}.p0.p0.i32(ptr, ptr, i32, i1)"
    )
    .unwrap();
    for (id, initializer) in globals.dense_initializers.iter().enumerate() {
        writeln!(
            output,
            "@.vita.dense.{id} = private unnamed_addr constant {initializer}"
        )
        .unwrap();
    }
    for (index, text) in globals.texts.iter().enumerate() {
        let encoded = encode_text(text);
        writeln!(
            output,
            "@.vita.text.{index} = private unnamed_addr constant [{} x i8] c\"{encoded}\"",
            text.len() + 1
        )
        .unwrap();
    }
    for (index, (width, values)) in globals.packed_arrays.iter().enumerate() {
        let layout = format!("[{} x i{width}]", values.len());
        let data = values
            .iter()
            .map(|value| format!("i{width} {value}"))
            .collect::<Vec<_>>()
            .join(", ");
        let align = width / 8;
        writeln!(
            output,
            "@.vita.packed.{index} = private unnamed_addr constant {layout} [{data}], align {align}"
        )
        .unwrap();
    }
    if freestanding {
        output.push_str(FREESTANDING_RUNTIME);
    } else {
        output.push_str("\ndeclare i32 @printf(ptr, ...)\ndeclare i32 @puts(ptr)\ndeclare i32 @putchar(i32)\ndeclare i32 @fflush(ptr)\ndeclare i64 @write(i32, ptr, i64)\ndeclare void @exit(i32) noreturn\n");
    }
    declare_checked_arithmetic(&mut output);
    if !freestanding {
        output.push_str("\ndefine internal void @__vita_fail(ptr %message, i64 %length) noreturn {\nentry:\n  call i32 @fflush(ptr null)\n  %written = call i64 @write(i32 2, ptr %message, i64 %length)\n  call void @exit(i32 70)\n  unreachable\n}\n\n");
    }
    if globals.stack_guard {
        output.push_str(&bootstrap::native_stack_guard());
    }
    // The scoped thread runtime also uses the raw allocation and word primitives.
    let needs_workers = globals.threads || !globals.count_workers.is_empty();
    if !globals.gpu_images.is_empty() {
        if !globals.cells && !globals.cell_arrays && !globals.text_storage && !needs_workers {
            output.push_str("declare ptr @malloc(i64)\ndeclare void @free(ptr)\n");
        }
        for (index, image) in globals.gpu_images.iter().enumerate() {
            let encoded = image
                .iter()
                .map(|byte| format!("\\{byte:02X}"))
                .collect::<String>();
            writeln!(
                output,
                "@.vita.gpu.image.{index} = private constant [{} x i8] c\"{encoded}\", align 8",
                image.len()
            )
            .unwrap();
        }
        gpu_pointwise::emit_runtime(&mut output);
    }
    if globals.cells || globals.cell_arrays || globals.text_storage || needs_workers {
        output.push_str(TEXT_STORAGE);
        output.push_str(bootstrap::text_storage());
        output.push_str(include_str!("raw_memory.ll"));
    }
    if globals.cells || globals.cell_arrays {
        output.push_str(CELL_RUNTIME);
        output.push_str(bootstrap::memory());
    }
    if globals.cell_arrays {
        for (name, emitted) in [
            ("compact_aggregates", globals.emits_compact_maps),
            ("inline_enum_headers", globals.emits_inline_enum_headers),
            (
                "coalesced_enum_payloads",
                globals.emits_coalesced_enum_payloads,
            ),
            ("coalesced_enum_workers", needs_workers),
            ("inline_record_fields", globals.emits_inline_record_fields),
        ] {
            writeln!(output, "@.vita.{name} = private constant i1 {emitted}").unwrap();
        }
        writeln!(
            output,
            "@.vita.packed_tables = private constant i1 {}",
            globals.extended_packed
        )
        .unwrap();
        output.push_str(CELL_ARRAY_RUNTIME);
        output.push_str(PACKED_ARRAY_RUNTIME);
        output.push_str(include_str!("packed_scan.ll"));
    }
    for symbol in &globals.buffer_symbols {
        writeln!(output, "declare void @{symbol}(ptr, i64)").unwrap();
    }
    for symbol in &globals.c_text_symbols {
        if symbol.starts_with(vita_core::ir::HOST_TEXT_PREFIX) {
            assert!(
                host::provides(symbol),
                "unknown hosted text operation {symbol}"
            );
        } else {
            writeln!(output, "declare extern_weak ptr @{symbol}(ptr, i64, ptr)").unwrap();
        }
    }
    buffer::emit_runtime(&mut output, &globals.buffer_layouts);
    if globals.storage {
        output.push_str(include_str!("storage.ll"));
    }
    if needs_workers || globals.sync {
        bootstrap_sync::emit(&mut output, needs_workers, unit.map(|_| has_entry));
    }
    if globals.threads {
        output.push_str(include_str!("thread.ll"));
    }
    if globals.map_cycle_check {
        output.push_str(include_str!("row_cycle.ll"));
    }
    if globals.print_i128 || globals.text_scalar || globals.print_char || globals.print_f128 {
        output.push_str(scalars::stdout_runtime(freestanding));
    }
    if globals.read_input || globals.scalar_result {
        output.push_str(include_str!("scalar_result.ll"));
    }
    if globals.octet_runtime || globals.read_input || !globals.c_text_symbols.is_empty() {
        output.push_str(include_str!("utf8.ll"));
    }
    if globals.read_input {
        assert!(!freestanding, "checked read input requires hosted stdin");
        output.push_str(include_str!("input.ll"));
    }
    if globals.print_i128 {
        output.push_str(scalars::PRINT_I128);
    }
    if globals.print_float {
        output.push_str(scalars::PRINT_FLOAT);
    }
    if globals.print_f128 || globals.primitive_quad {
        output.push_str("\ndeclare i32 @strfromf128(ptr, i64, ptr, fp128)\n");
    }
    if globals.print_f128 {
        output.push_str(include_str!("quad.ll"));
    }
    if globals.primitive_runtime {
        primitives::emit_runtime(&mut output, globals.primitive_quad);
    }
    if globals.unicode_case {
        output.push_str(include_str!(concat!(env!("OUT_DIR"), "/unicode_case.ll")));
        output.push_str(&bootstrap::modules::UNICODE_CASE.lower());
    }
    if globals.octet_runtime {
        octets::emit_runtime(&mut output);
    }
    primitives::emit_sqrt_declarations(&mut output, globals.primitive_sqrt);
    primitives::emit_math_declarations(&mut output, &globals.primitive_math);
    if globals.primitive_runtime || globals.print_float || globals.narrow_float_conversion {
        output.push_str(include_str!("narrow_float.ll"));
    }
    if globals.integer_narrow_float {
        output.push_str(include_str!("integer_narrow_float.ll"));
    }
    if globals.text_scalar {
        output.push_str(scalars::TEXT);
    }
    if globals.print_char {
        output.push_str(scalars::PRINT_CHAR);
    }
    if globals.parallel_journals {
        output.push_str("declare ptr @calloc(i64, i64)\n");
    }
    if !globals.count_workers.is_empty() {
        output.push_str(include_str!("auto_parallel.ll"));
        for worker in &globals.count_workers {
            output.push_str(worker);
        }
    }
    time::emit_declarations(&mut output, &globals);
    if globals.thread_count {
        output.push_str("declare i64 @sysconf(i32)\n");
    }
    host::emit(
        &mut output,
        &globals.c_text_symbols,
        unit.map(|_| has_entry),
    );
    if let Some((owner, owners)) = unit {
        let mut promises = BTreeMap::new();
        for (index, ordinal) in globals.managed_borrows.published() {
            promises.insert((&symbols[index], ordinal), "hidden constant i8 1");
        }
        for (&(index, ordinal), &predicted) in &globals.foreign_borrows {
            if predicted {
                promises.insert((&symbols[index], ordinal), "extern_weak hidden constant i8");
            }
        }
        for ((symbol, ordinal), declaration) in promises {
            writeln!(output, "{symbol}_readonly_v1_{ordinal} = {declaration}").unwrap();
        }
        if globals.foreign_borrows.values().any(|&predicted| predicted) {
            output.push_str(include_str!("optional_lease.ll"));
        }
        let mut references: Vec<_> = globals
            .function_references
            .into_iter()
            .filter(|&index| owners[index] != owner)
            .collect();
        references.sort_unstable_by_key(|&index| &symbols[index]);
        for index in references {
            let function = &program.functions[index];
            let parameters = function
                .parameters
                .iter()
                .map(|&local| ty(&function.locals[local].ty))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                output,
                "declare hidden {} {}({parameters})",
                abi_result(function),
                symbols[index]
            )
            .unwrap();
        }
    }
    output.push_str(&bodies);
    output
}

fn encode_text(text: &str) -> String {
    text.as_bytes()
        .iter()
        .copied()
        .chain(std::iter::once(0))
        .map(|byte| format!("\\{byte:02X}"))
        .collect()
}

fn is_owned_cell(ty: &Type) -> bool {
    matches!(ty, Type::Cell(_)) || is_cell_map(ty)
}

fn is_cell_map(ty: &Type) -> bool {
    matches!(
        ty,
        Type::CellArray(..)
            | Type::CellRecord { .. }
            | Type::CellEnum { .. }
            | Type::CellNominal(_)
    )
}

fn may_replace_map(expression: &Expression) -> bool {
    use ExpressionKind::*;
    match &expression.kind {
        Call { .. } | CellMethodCall { .. } | BlockValue { .. } | IfValue { .. } => true,
        CellNew(value)
        | CellRead(value)
        | CTextCall { value, .. }
        | UnwrapResult(value)
        | CellArrayLength(value)
        | Length(value)
        | CheckedNegate(value)
        | Not(value)
        | Try(value, _)
        | ReleaseCells { value, .. }
        | CellAccess { cell: value, .. }
        | CellGrant(value)
        | CellRecordField {
            receiver: value, ..
        }
        | Field { base: value, .. } => may_replace_map(value),
        CellArrayNew(values)
        | CellRecordNew(values)
        | Array(values)
        | Construct(values)
        | Parallel { args: values, .. }
        | Time { args: values, .. }
        | Sync { args: values }
        | Primitive { args: values, .. }
        | Storage { args: values, .. }
        | Variant { values, .. } => values.iter().any(may_replace_map),
        CheckArrayLength {
            array: left,
            length: right,
            ..
        }
        | CellArrayIndex {
            array: left,
            index: right,
        }
        | IndexChecked {
            slice: left,
            index: right,
        }
        | IndexProven {
            slice: left,
            index: right,
        }
        | CheckedBinary { left, right, .. }
        | BinaryProven { left, right, .. }
        | Compare { left, right, .. }
        | Logical { left, right, .. } => may_replace_map(left) || may_replace_map(right),
        CellArraySlice {
            array, start, end, ..
        } => may_replace_map(array) || may_replace_map(start) || may_replace_map(end),
        Integer(_)
        | Text(_)
        | ReadInput { .. }
        | Boolean(_)
        | Unit
        | Local(_)
        | Move(_)
        | SharedSlice(_)
        | MutableSlice(_)
        | IncrementProven(_)
        | ThreadCount => false,
    }
}

fn contains_text(ty: &Type) -> bool {
    match ty {
        Type::Scalar(scalar) | Type::Cell(scalar) => scalar.managed_bytes(),
        Type::CellNominal(_) => true,
        Type::CellArray(element, _) => contains_text(element),
        Type::CellRecord { fields, .. } => fields.iter().any(|(_, ty)| contains_text(ty)),
        Type::CellEnum { variants, .. } => variants
            .iter()
            .any(|(_, ty)| ty.as_ref().is_some_and(contains_text)),
        Type::Enum { variants, .. } => variants
            .iter()
            .any(|(_, fields)| fields.iter().any(|scalar| scalar.managed_bytes())),
        _ => false,
    }
}

fn owns_local(ty: &Type) -> bool {
    is_owned_cell(ty) || is_managed_bytes(ty)
}

fn is_managed_bytes(ty: &Type) -> bool {
    matches!(ty, Type::Scalar(scalar) if scalar.managed_bytes())
}

fn abi_result(function: &Function) -> String {
    if !function.receiver {
        return ty(&function.result);
    }
    if function.result == Type::Unit {
        return "{ ptr, i1 }".to_string();
    }
    format!("{{ {}, {{ ptr, i1 }} }}", ty(&function.result))
}

fn packed_width(scalar: Scalar) -> Option<u32> {
    match scalar {
        PACKED_I32 | Scalar::Float(32) => Some(32),
        Scalar::Integer {
            bits: 64,
            signed: true,
        }
        | Scalar::Float(64) => Some(64),
        _ => None,
    }
}

fn scalar_literal_bits(value: &Expression, scalar: Scalar) -> Option<i128> {
    match &value.kind {
        ExpressionKind::Integer(bits) => Some(*bits),
        ExpressionKind::CheckedNegate(operand) if scalar.floating() => {
            let ExpressionKind::Integer(bits) = operand.kind else {
                return None;
            };
            Some(bits ^ (1i128 << (scalar.bits() - 1)))
        }
        _ => None,
    }
}

fn packed_literal(element: &Expression) -> Option<(Scalar, i64)> {
    let ExpressionKind::CellNew(value) = &element.kind else {
        return None;
    };
    let scalar = value.ty.scalar()?;
    let width = packed_width(scalar)?;
    let bits = scalar_literal_bits(value, scalar)?;
    let bits = if width == 32 {
        i64::from(bits as i32)
    } else {
        bits as i64
    };
    Some((scalar, bits))
}

fn ty(ty: &Type) -> String {
    match ty {
        Type::Cell(_)
        | Type::CellArray(..)
        | Type::CellRecord { .. }
        | Type::CellEnum { .. }
        | Type::CellNominal(_) => "{ ptr, i1 }".to_string(),
        Type::Scalar(scalar) => format!("i{}", scalar.bits()),
        Type::Array(scalar, length) => format!("[{length} x i{}]", scalar.bits()),
        Type::Slice(..) => "{ ptr, i64 }".to_string(),
        Type::Struct { fields, .. } => format!(
            "{{ {} }}",
            fields
                .iter()
                .map(|scalar| format!("i{}", scalar.bits()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Type::Unit => "void".to_string(),
        Type::Param { .. } => unreachable!("type parameters are monomorphized before lowering"),
        Type::Enum { .. } => {
            let (slots, _) = ty.enum_layout();
            let mut fields = vec!["i32".to_string()];
            fields.extend(slots.iter().map(|scalar| format!("i{}", scalar.bits())));
            format!("{{ {} }}", fields.join(", "))
        }
    }
}

#[derive(Default)]
struct Globals {
    recursive: Vec<bool>,
    gpu_artifacts: gpu_pointwise::Artifacts,
    gpu_images: Vec<Vec<u8>>,
    stack_guard: bool,
    auto_parallel: bool,
    native_proofs: bool,
    compact_aggregates: bool,
    // Compact managed representations stay inside this module. The runtime
    // only needs to recognize the representations that lowering emitted.
    emits_compact_maps: bool,
    emits_inline_enum_headers: bool,
    emits_coalesced_enum_payloads: bool,
    emits_inline_record_fields: bool,
    count_workers: Vec<String>,
    parallel_journals: bool,
    threads: bool,
    sync: bool,
    thread_count: bool,
    clock_gettime: bool,
    clock_nanosleep: bool,
    read_input: bool,
    primitive_runtime: bool,
    primitive_quad: bool,
    unicode_case: bool,
    octet_runtime: bool,
    scalar_result: bool,
    primitive_sqrt: [bool; 3],
    integer_narrow_float: bool,
    narrow_float_conversion: bool,
    primitive_math: std::collections::BTreeSet<(vita_core::ir::FloatMath, u32)>,
    print_i128: bool,
    print_float: bool,
    print_f128: bool,
    text_scalar: bool,
    text_storage: bool,
    print_char: bool,
    texts: Vec<String>,
    packed_arrays: Vec<(u32, Vec<i64>)>,
    extended_packed: bool,
    written_rows: BTreeMap<(usize, Span), row_layout::Leaves>,
    dense_initializers: Vec<String>,
    buffer_symbols: Vec<String>,
    c_text_symbols: Vec<String>,
    buffer_layouts: Vec<(u32, bool)>,
    freestanding: bool,
    cells: bool,
    cell_arrays: bool,
    map_cycle_check: bool,
    storage: bool,
    function_references: BTreeSet<usize>,
    record_borrows: aggregate::Borrows,
    managed_borrows: managed_borrow::Summaries,
    split_functions: Option<BTreeSet<usize>>,
    foreign_borrows: BTreeMap<(usize, usize), bool>,
    borrowed_records: BTreeSet<usize>,
}

impl Globals {
    fn scalar_printer(&mut self, scalar: Scalar) -> Option<&'static str> {
        match scalar {
            Scalar::Float(16) => {
                self.print_float = true;
                Some("@__vita_print_f16")
            }
            Scalar::BFloat16 => {
                self.print_float = true;
                Some("@__vita_print_bf16")
            }
            Scalar::Float(32) => {
                self.print_float = true;
                Some("@__vita_print_f32")
            }
            Scalar::Float(64) => {
                self.print_float = true;
                Some("@__vita_print_f64")
            }
            Scalar::Float(128) => {
                self.print_f128 = true;
                Some("@__vita_print_f128")
            }
            Scalar::Char => {
                self.print_char = true;
                Some("@__vita_print_char")
            }
            Scalar::Octets => unreachable!("checked print operand"),
            Scalar::Str => {
                self.text_scalar = true;
                Some("@__vita_print_str")
            }
            Scalar::Integer { bits: 128, .. } => {
                self.print_i128 = true;
                Some("@__vita_print_i128")
            }
            _ => None,
        }
    }

    fn text(&mut self, text: &str) -> String {
        let index = if let Some(index) = self.texts.iter().position(|existing| existing == text) {
            index
        } else {
            self.texts.push(text.to_string());
            self.texts.len() - 1
        };
        format!("@.vita.text.{index}")
    }
}

enum PathProjection<'a> {
    Field(usize),
    Index(&'a Expression),
}

struct ProjectedPath {
    parent: String,
    offsets: Vec<String>,
    snapshots: Vec<String>,
}

fn path_projection(projection: &CellProjection) -> PathProjection<'_> {
    match projection {
        CellProjection::Field(field) => PathProjection::Field(*field),
        CellProjection::Index(index) => PathProjection::Index(index),
    }
}

enum Temporary {
    Text(String),
    Cell(String),
    Map(String),
}

struct Emitter<'program, 'globals> {
    program: &'program Program,
    function: &'program Function,
    globals: &'globals mut Globals,
    symbols: &'program [String],
    output: String,
    register: usize,
    next_label: usize,
    function_index: usize,
    worker: Option<parallel_region::Worker>,
    current_label: String,
    terminated: bool,
    loops: Vec<(String, String, usize)>,
    temporaries: Vec<Temporary>,
    primitive_slots: Vec<String>,
    dense_arrays: BTreeMap<usize, dense_array::DenseArray>,
    scan_leaves: BTreeMap<leaf_scan::ArrayPath, leaf_scan::Leaf>,
    sparse_copy: Option<sparse_copy::Overlay>,
    path_reuse: path_reuse::Cache,
    dominated_bound: Option<dominated_bounds::Bound>,
    records: aggregate::Records,
    deferred_records: aggregate::Records,
    reusable_records: BTreeMap<usize, usize>,
    record_parameter: Option<usize>,
    cell_scopes: Vec<Vec<usize>>,
    text_slots: Vec<String>,
    text_stack_bytes: usize,
    text_can_stay_in_frame: bool,
}

impl<'program, 'globals> Emitter<'program, 'globals> {
    fn new(
        program: &'program Program,
        function: &'program Function,
        globals: &'globals mut Globals,
        symbols: &'program [String],
    ) -> Self {
        Self {
            program,
            function,
            globals,
            symbols,
            output: String::new(),
            register: 0,
            next_label: 0,
            function_index: 0,
            worker: None,
            current_label: "entry".to_string(),
            terminated: false,
            loops: Vec::new(),
            temporaries: Vec::new(),
            primitive_slots: Vec::new(),
            dense_arrays: BTreeMap::new(),
            scan_leaves: BTreeMap::new(),
            sparse_copy: None,
            path_reuse: path_reuse::Cache::default(),
            dominated_bound: None,
            records: BTreeMap::new(),
            deferred_records: BTreeMap::new(),
            reusable_records: BTreeMap::new(),
            record_parameter: None,
            cell_scopes: Vec::new(),
            text_slots: Vec::new(),
            text_stack_bytes: 0,
            text_can_stay_in_frame: !contains_text(&function.result)
                && !function
                    .parameters
                    .iter()
                    .any(|&local| contains_text(&function.locals[local].ty)),
        }
    }

    fn line(&mut self, text: impl AsRef<str>) {
        writeln!(self.output, "  {}", text.as_ref()).unwrap();
    }

    fn value(&mut self, text: impl AsRef<str>) -> String {
        let name = format!("%value.{}", self.register);
        self.register += 1;
        self.line(format!("{name} = {}", text.as_ref()));
        name
    }

    fn fresh_label(&mut self) -> String {
        let label = format!("block.{}", self.next_label);
        self.next_label += 1;
        label
    }

    fn label(&mut self, label: &str) {
        writeln!(self.output, "{label}:").unwrap();
        self.current_label = label.to_string();
        self.terminated = false;
    }

    fn branch(&mut self, label: &str) {
        self.line(format!("br label %{label}"));
        self.terminated = true;
    }

    fn conditional(&mut self, condition: &str, success: &str, failure: &str) {
        self.line(format!(
            "br i1 {condition}, label %{success}, label %{failure}"
        ));
        self.terminated = true;
    }

    fn guard(&mut self, condition: &str, kind: FailureKind, span: Span) {
        let success = self.fresh_label();
        if self.worker.is_some() {
            self.conditional(condition, &success, "retry");
            self.label(&success);
            return;
        }
        let failure = self.fresh_label();
        self.conditional(condition, &success, &failure);
        self.label(&failure);
        let message = kind.diagnostic_at(span, self.program.source_file(span));
        let global = self.globals.text(&message);
        self.line(format!(
            "call void @__vita_fail(ptr {global}, i64 {})",
            message.len()
        ));
        self.line("unreachable");
        self.terminated = true;
        self.label(&success);
    }

    fn function_reference(&mut self, index: usize) -> &'program str {
        self.globals.function_references.insert(index);
        &self.symbols[index]
    }

    fn parameter_layout(&self, local: usize) -> String {
        if self.record_parameter == Some(local) {
            aggregate::layout(&self.records[&local])
        } else {
            ty(&self.function.locals[local].ty)
        }
    }

    fn function(mut self, index: usize, split: bool) -> String {
        self.function_index = index;
        if self.globals.compact_aggregates {
            self.deferred_records = aggregate::deferred_records(self.function, &self.records);
            self.reusable_records = aggregate::reusable_records(self.function);
        }
        let parameters = self
            .function
            .parameters
            .iter()
            .enumerate()
            .map(|(ordinal, &local)| {
                let layout = self.parameter_layout(local);
                format!("{layout} %argument.{ordinal}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let linkage = if split { "hidden" } else { "internal" };
        let symbol = &self.symbols[index];
        let suffix = if self.record_parameter.is_some() {
            "_record"
        } else {
            ""
        };
        writeln!(
            self.output,
            "define {linkage} {} {symbol}{suffix}({parameters}) {{",
            abi_result(self.function)
        )
        .unwrap();
        self.label("entry");
        let text_entry = self.output.len();
        if self.globals.recursive.get(index) == Some(&true) {
            self.globals.stack_guard = true;
            let name = self
                .function
                .name
                .rsplit('.')
                .next()
                .unwrap_or(&self.function.name);
            let name = name
                .trim_start_matches('#')
                .split('#')
                .next()
                .unwrap_or(name);
            let message = format!("vita: native stack limit reached in {name}\n");
            let text = self.globals.text(&message);
            self.line(format!(
                "call void @__vita_check_stack(ptr {text}, i64 {})",
                message.len()
            ));
        }
        for (local, info) in self.function.locals.iter().enumerate() {
            if let Some(fields) = self.records.get(&local) {
                self.line(format!(
                    "%slot.{local} = alloca {}",
                    aggregate::layout(fields)
                ));
                continue;
            }
            if let Some(array) = self.dense_arrays.get(&local) {
                let bits = array.storage_bits();
                let length = array.values.len();
                self.line(format!(
                    "%slot.{local} = alloca [{length} x i{bits}], align {}",
                    bits / 8
                ));
                continue;
            }
            if let Some(fields) = self.deferred_records.get(&local) {
                self.line(format!(
                    "%record.frame.{local} = alloca {}",
                    aggregate::layout(fields)
                ));
                self.line(format!("%record.pending.{local} = alloca i1"));
                self.line(format!("store i1 false, ptr %record.pending.{local}"));
            }
            if self.reusable_records.contains_key(&local) {
                self.line(format!("%record.reusable.{local} = alloca ptr"));
                self.line(format!("store ptr null, ptr %record.reusable.{local}"));
            }
            self.line(format!("%slot.{local} = alloca {}", ty(&info.ty)));
            self.globals.cells |= matches!(info.ty, Type::Cell(_));
            self.globals.cell_arrays |= is_cell_map(&info.ty);
            if is_owned_cell(&info.ty) {
                self.line(format!(
                    "store {{ ptr, i1 }} zeroinitializer, ptr %slot.{local}"
                ));
            }
            if is_managed_bytes(&info.ty) {
                self.line(format!("store i128 0, ptr %slot.{local}"));
            }
            if info.drop.is_some() {
                self.line(format!("%flag.{local} = alloca i1"));
                self.line(format!("store i1 false, ptr %flag.{local}"));
            }
        }
        for (ordinal, &local) in self.function.parameters.iter().enumerate() {
            self.line(format!(
                "store {} %argument.{ordinal}, ptr %slot.{local}",
                self.parameter_layout(local)
            ));
            if self.function.locals[local].drop.is_some() {
                self.line(format!("store i1 true, ptr %flag.{local}"));
            }
        }
        self.block(&self.function.body);
        assert!(self.terminated, "checked function must return");
        let mut text_initializers = String::new();
        for (index, literal) in self.text_slots.iter().enumerate() {
            let size = literal.len() + 1;
            let encoded = encode_text(literal);
            writeln!(
                text_initializers,
                "  %text.slot.{index} = alloca [{size} x i8], align 1"
            )
            .unwrap();
            writeln!(
                text_initializers,
                "  store [{size} x i8] c\"{encoded}\", ptr %text.slot.{index}, align 1"
            )
            .unwrap();
        }
        for (index, layout) in self.primitive_slots.iter().enumerate() {
            writeln!(
                text_initializers,
                "  %primitive.slot.{index} = alloca {layout}, align 16"
            )
            .unwrap();
        }
        self.output.insert_str(text_entry, &text_initializers);
        self.output.push_str("}\n\n");
        self.output
    }

    /// Runs the destructor of `local` if its drop flag is set, clearing the flag first.
    fn drop(&mut self, local: usize) {
        let destructor = self.function.locals[local].drop.unwrap();
        let flag = self.value(format!("load i1, ptr %flag.{local}"));
        let live = self.fresh_label();
        let done = self.fresh_label();
        self.conditional(&flag, &live, &done);
        self.label(&live);
        self.line(format!("store i1 false, ptr %flag.{local}"));
        let layout = ty(&self.function.locals[local].ty);
        let value = self.value(format!("load {layout}, ptr %slot.{local}"));
        let symbol = self.function_reference(destructor);
        self.line(format!("call void {symbol}({layout} {value})"));
        self.branch(&done);
        self.label(&done);
    }

    fn cell_pointer(&mut self, cell: &str) -> String {
        self.value(format!("extractvalue {{ ptr, i1 }} {cell}, 0"))
    }

    fn cell_pointer_and_grant(&mut self, cell: &str) -> (String, String) {
        let pointer = self.cell_pointer(cell);
        let grant = self.value(format!("extractvalue {{ ptr, i1 }} {cell}, 1"));
        (pointer, grant)
    }

    fn release_reference(&mut self, pointer: &str, ty: &Type) {
        let target = if is_cell_map(ty) { "array" } else { "cell" };
        self.line(format!("call void @__vita_{target}_release(ptr {pointer})"));
    }

    fn release_cell(&mut self, cell: &str, ty: &Type) {
        let pointer = self.cell_pointer(cell);
        self.release_reference(&pointer, ty);
    }

    fn release_slot(&mut self, local: usize) {
        if self.dense_arrays.contains_key(&local) || self.records.contains_key(&local) {
            return;
        }
        if is_managed_bytes(&self.function.locals[local].ty) {
            let value = self.value(format!("load i128, ptr %slot.{local}"));
            self.release_text(&value);
            self.line(format!("store i128 0, ptr %slot.{local}"));
            return;
        }
        if self.deferred_records.contains_key(&local) {
            self.line(format!("store i1 false, ptr %record.pending.{local}"));
        }
        let cell = self.value(format!("load {{ ptr, i1 }}, ptr %slot.{local}"));
        if let Some(length) = self.reusable_records.get(&local).copied() {
            let map = self.cell_pointer(&cell);
            self.line(format!(
                "call void @__vita_record_recycle(ptr {map}, ptr %record.reusable.{local}, i64 {length})"
            ));
        } else {
            self.release_cell(&cell, &self.function.locals[local].ty);
        }
        self.line(format!(
            "store {{ ptr, i1 }} zeroinitializer, ptr %slot.{local}"
        ));
    }

    fn release_cells<'a>(&mut self, locals: impl IntoIterator<Item = &'a usize>) {
        for &local in locals {
            if owns_local(&self.function.locals[local].ty) {
                self.release_slot(local);
            }
        }
    }

    fn track_reference(&mut self, pointer: &str, layout: &Type) {
        self.temporaries.push(if is_cell_map(layout) {
            Temporary::Map(pointer.to_owned())
        } else {
            Temporary::Cell(pointer.to_owned())
        });
    }

    fn track_map(&mut self, pointer: &str) {
        self.temporaries.push(Temporary::Map(pointer.to_owned()));
    }

    fn forget_map(&mut self, pointer: &str) {
        let index = self
            .temporaries
            .iter()
            .rposition(|temporary| matches!(temporary, Temporary::Map(map) if map == pointer))
            .expect("owned projected parent");
        self.temporaries.remove(index);
    }

    fn track_value(&mut self, value: &str, layout: &Type) {
        if is_owned_cell(layout) {
            let pointer = self.cell_pointer(value);
            self.track_reference(&pointer, layout);
        } else if is_managed_bytes(layout) {
            self.globals.text_storage = true;
            self.temporaries.push(Temporary::Text(value.to_owned()));
        }
    }

    // These operands belong to the enclosing evaluation. Emitting cleanup on
    // one control-flow edge leaves the list intact for alternate paths.
    fn release_temporaries(&mut self, depth: usize) {
        for index in (depth..self.temporaries.len()).rev() {
            let (value, function) = match &self.temporaries[index] {
                Temporary::Text(value) => (format!("i128 {value}"), "__vita_text_release"),
                Temporary::Cell(value) => (format!("ptr {value}"), "__vita_cell_release"),
                Temporary::Map(value) => (format!("ptr {value}"), "__vita_array_release"),
            };
            self.line(format!("call void @{function}({value})"));
        }
    }

    fn return_value(&mut self, value: &str) {
        self.release_temporaries(0);
        let result_layout = abi_result(self.function);
        let result = if self.function.receiver {
            let receiver = self.load_owned_cell(self.function.parameters[0]);
            if self.function.result == Type::Unit {
                receiver
            } else {
                let layout = ty(&self.function.result);
                let pair = self.value(format!(
                    "insertvalue {result_layout} zeroinitializer, {layout} {value}, 0"
                ));
                self.value(format!(
                    "insertvalue {result_layout} {pair}, {{ ptr, i1 }} {receiver}, 1"
                ))
            }
        } else {
            value.to_string()
        };
        self.release_function_cells();
        if result_layout == "void" {
            self.line("ret void");
        } else {
            self.line(format!("ret {result_layout} {result}"));
        }
        self.terminated = true;
    }

    fn release_function_cells(&mut self) {
        for (local, info) in self.function.locals.iter().enumerate().rev() {
            if owns_local(&info.ty) {
                self.release_slot(local);
            }
            if self.reusable_records.contains_key(&local) {
                let map = self.value(format!("load ptr, ptr %record.reusable.{local}"));
                self.line(format!("call void @__vita_array_release(ptr {map})"));
            }
        }
    }

    fn release_loop_cells(&mut self, depth: usize) {
        let locals: Vec<_> = self.cell_scopes[depth..]
            .iter()
            .rev()
            .flatten()
            .copied()
            .collect();
        self.release_cells(&locals);
    }

    fn load_cell_handle(&mut self, local: usize) -> String {
        if self.deferred_records.contains_key(&local) {
            self.materialize_record(local);
        }
        self.value(format!("load {{ ptr, i1 }}, ptr %slot.{local}"))
    }

    fn load_owned_cell(&mut self, local: usize) -> String {
        let value = self.load_cell_handle(local);
        let pointer = self.cell_pointer(&value);
        self.line(format!("call void @__vita_cell_retain(ptr {pointer})"));
        value
    }

    fn i64_array<const N: usize>(&mut self, values: [String; N]) -> String {
        self.globals.cell_arrays = true;
        self.globals.cells = true;
        let array = self.value(format!("call ptr @__vita_array_new(i64 {N})"));
        for (index, value) in values.into_iter().enumerate() {
            let data = self.widen_cell_data(value, 64);
            let cell = self.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 false)"));
            let entry = self.wrap_cell(&cell);
            let slot = self.value(format!(
                "call ptr @__vita_array_at(ptr {array}, i64 {index})"
            ));
            self.line(format!("store {{ ptr, i1 }} {entry}, ptr {slot}"));
        }
        self.wrap_cell(&array)
    }

    fn wrap_cell(&mut self, pointer: &str) -> String {
        self.value(format!(
            "insertvalue {{ ptr, i1 }} zeroinitializer, ptr {pointer}, 0"
        ))
    }

    fn store_cell(&mut self, local: usize, pointer: &str) {
        self.store_cell_with_grant(local, pointer, "false");
    }

    fn store_cell_with_grant(&mut self, local: usize, pointer: &str, grant: &str) {
        let value = self.wrap_cell(pointer);
        let value = self.value(format!("insertvalue {{ ptr, i1 }} {value}, i1 {grant}, 1"));
        self.line(format!("store {{ ptr, i1 }} {value}, ptr %slot.{local}"));
    }

    fn map_field_cell(&mut self, map: &str, field: usize) -> String {
        let slot = self.value(format!("call ptr @__vita_array_at(ptr {map}, i64 {field})"));
        self.value(format!("load ptr, ptr {slot}"))
    }

    fn consume_record_field(&mut self, map: &str, field: usize) -> String {
        if self.globals.native_proofs {
            return self.value(format!(
                "call ptr @__vita_project_owned_field(ptr {map}, i64 {field})"
            ));
        }
        let child = self.map_field_cell(map, field);
        self.line(format!("call void @__vita_cell_retain(ptr {child})"));
        self.line(format!("call void @__vita_array_release(ptr {map})"));
        child
    }

    fn enum_tag(&mut self, map: &str) -> String {
        self.value(format!("call i64 @__vita_enum_get_tag(ptr {map})"))
    }

    fn read_cell_data(&mut self, pointer: &str, bits: u32) -> String {
        let address = self.value(format!(
            "getelementptr inbounds %vita.cell, ptr {pointer}, i32 0, i32 1"
        ));
        let data = self.value(format!("load i128, ptr {address}, align 8"));
        if bits == 128 {
            data
        } else {
            self.value(format!("trunc i128 {data} to i{bits}"))
        }
    }

    fn write_cell_data(&mut self, pointer: &str, data: &str) {
        self.line(format!(
            "call void @__vita_cell_write(ptr {pointer}, i128 {data})"
        ));
    }

    fn retain_text(&mut self, text: &str) {
        self.globals.text_storage = true;
        self.line(format!("call void @__vita_text_retain(i128 {text})"));
    }

    fn release_text(&mut self, text: &str) {
        self.globals.text_storage = true;
        self.line(format!("call void @__vita_text_release(i128 {text})"));
    }

    fn text_literal(&mut self, text: &str) -> String {
        let existing = self.text_slots.iter().position(|slot| slot == text);
        let size = text.len() + 1;
        // No returned reference or borrowed text-bearing parameter can outlive
        // this frame and reach one of its literals. Immutable literal bytes may
        // therefore be reused for every evaluation within this activation.
        if self.text_can_stay_in_frame
            && (existing.is_some() || self.text_stack_bytes + size <= 65536)
        {
            let index = existing.unwrap_or_else(|| {
                self.text_stack_bytes += size;
                self.text_slots.push(text.to_owned());
                self.text_slots.len() - 1
            });
            let address = self.value(format!("ptrtoint ptr %text.slot.{index} to i128"));
            let length = (text.len() as u128) << 64;
            return self.value(format!("or i128 {address}, {length}"));
        }
        self.globals.text_storage = true;
        let data = self.globals.text(text);
        self.value(format!(
            "call i128 @__vita_text_copy(ptr {data}, i64 {})",
            text.len()
        ))
    }

    fn bound_in_arm(
        &self,
        condition: &Expression,
        taken: bool,
        block: &Block,
        tail: Option<&Expression>,
    ) -> Option<dominated_bounds::Bound> {
        if !self.globals.native_proofs || self.worker.is_some() {
            return None;
        }
        dominated_bounds::Bound::prove(self.function, condition, taken, block, tail)
    }

    fn index_is_guarded(&mut self, slot: usize, at: &Expression) -> bool {
        if self
            .dominated_bound
            .is_some_and(|proof| proof.covers(slot, at))
        {
            self.line("; dominated-bounds/v1");
            true
        } else {
            false
        }
    }

    fn check_array_index(&mut self, pointer: &str, index: &str, span: Span) {
        let length = self.value(format!("call i64 @__vita_map_header(ptr {pointer})"));
        let valid = self.value(format!("icmp ult i64 {index}, {length}"));
        self.guard(&valid, FailureKind::Bounds, span);
    }

    fn checked_array_at(&mut self, pointer: &str, index: &str, span: Span) -> String {
        self.check_array_index(pointer, index, span);
        self.value(format!(
            "call ptr @__vita_index_at(ptr {pointer}, i64 {index})"
        ))
    }

    fn initialize_dense_array(&mut self, local: usize) {
        let array = &self.dense_arrays[&local];
        let bits = array.storage_bits();
        let length = array.values.len();
        let bytes = length * bits as usize / 8;
        let alignment = bits / 8;
        let inline = if self.globals.freestanding {
            ".inline"
        } else {
            ""
        };
        let first = array.values[0];
        if (bits == 8 || first == 0) && array.values.iter().all(|&value| value == first) {
            self.line(format!("call void @llvm.memset{inline}.p0.i32(ptr align {alignment} %slot.{local}, i8 {first}, i32 {bytes}, i1 false)"));
            return;
        }
        let values = array
            .values
            .iter()
            .map(|value| format!("i{bits} {value}"))
            .collect::<Vec<_>>()
            .join(", ");
        let id = self.globals.dense_initializers.len();
        self.globals.dense_initializers.push(format!(
            "[{length} x i{bits}] [{values}], align {alignment}"
        ));
        self.line(format!("call void @llvm.memcpy{inline}.p0.p0.i32(ptr align {alignment} %slot.{local}, ptr align {alignment} @.vita.dense.{id}, i32 {bytes}, i1 false)"));
    }

    fn dense_array_address(&mut self, local: usize, index: &Expression) -> Option<String> {
        let array = &self.dense_arrays[&local];
        let bits = array.storage_bits();
        let length = array.values.len();
        let at = self.expression(index)?;
        if !self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.direct(local))
        {
            let valid = self.value(format!("icmp ult i64 {at}, {length}"));
            self.guard(&valid, FailureKind::Bounds, index.span);
        }
        parallel_region::claim(self, local, &at);
        Some(self.value(format!(
            "getelementptr inbounds i{bits}, ptr %slot.{local}, i64 {at}"
        )))
    }

    fn dense_array_update(
        &mut self,
        local: usize,
        index: &Expression,
        value: &Expression,
        compound: Option<Binary>,
        span: Span,
    ) -> Option<()> {
        let array = &self.dense_arrays[&local];
        let scalar = array.scalar;
        let bits = scalar.bits();
        let storage_bits = array.storage_bits();
        let address = self.dense_array_address(local, index)?;
        let left = compound.map(|_| self.value(format!("load i{bits}, ptr {address}")));
        let right = self.expression(value)?;
        let result = match compound {
            Some(operation) => self.arithmetic(operation, &left.unwrap(), &right, scalar, span),
            None => right,
        };
        let stored = if bits == storage_bits {
            result
        } else {
            assert!(compound.is_none() && dense_array::byte_literal(value));
            self.value(format!("trunc i{bits} {result} to i{storage_bits}"))
        };
        self.line(format!("store i{storage_bits} {stored}, ptr {address}"));
        Some(())
    }

    // The outer option denotes a terminating path. The inner option denotes
    // whether the array has a dense slot and the direct load was emitted.
    fn read_dense_array(&mut self, cell: &Expression) -> Option<Option<String>> {
        if let Some((local, base, index)) = dense_array::direct_read(cell)
            && let Some(array) = self.dense_arrays.get(&local)
        {
            let bits = array.scalar.bits();
            let storage_bits = array.storage_bits();
            self.release_dense_array_base(base);
            let address = self.dense_array_address(local, index)?;
            let loaded = self.value(format!("load i{storage_bits}, ptr {address}"));
            let value = if bits == storage_bits {
                loaded
            } else {
                self.value(format!("zext i{storage_bits} {loaded} to i{bits}"))
            };
            return Some(Some(value));
        }
        if let ExpressionKind::ReleaseCells { value, locals } = &cell.kind
            && let Some(result) = self.read_dense_array(value)?
        {
            self.release_cells(locals);
            return Some(Some(result));
        }
        Some(None)
    }

    fn release_dense_array_base(&mut self, base: &Expression) {
        if let ExpressionKind::ReleaseCells { value, locals } = &base.kind {
            self.release_dense_array_base(value);
            self.release_cells(locals);
        }
    }

    fn release_record_operand(&mut self, operand: &Expression) {
        match &operand.kind {
            ExpressionKind::ReleaseCells { value, locals } => {
                self.release_record_operand(value);
                self.release_cells(locals);
            }
            ExpressionKind::CellAccess {
                cell,
                shared: false,
            } => self.release_record_operand(cell),
            _ => {}
        }
    }

    fn record_address(&mut self, local: usize, field: usize) -> String {
        let layout = aggregate::layout(&self.records[&local]);
        self.value(format!(
            "getelementptr inbounds {layout}, ptr %slot.{local}, i32 0, i32 {field}"
        ))
    }

    fn read_record_field(&mut self, cell: &Expression) -> Option<String> {
        if let Some((local, receiver, field)) = aggregate::field_read(cell)
            && self.records.contains_key(&local)
        {
            self.release_record_operand(receiver);
            let layout = ty(&Type::Scalar(self.records[&local][field]));
            let address = self.record_address(local, field);
            return Some(self.value(format!("load {layout}, ptr {address}")));
        }
        if let ExpressionKind::ReleaseCells { value, locals } = &cell.kind {
            let value = self.read_record_field(value)?;
            self.release_cells(locals);
            return Some(value);
        }
        None
    }

    fn deferred_field_address(&mut self, local: usize, field: usize) -> String {
        let layout = aggregate::layout(&self.deferred_records[&local]);
        self.value(format!(
            "getelementptr inbounds {layout}, ptr %record.frame.{local}, i32 0, i32 {field}"
        ))
    }

    fn initialize_deferred_record(&mut self, local: usize, value: &Expression) -> Option<()> {
        let mut values = Vec::new();
        for payload in aggregate::initializer(value).expect("verified deferred initializer") {
            values.push((ty(&payload.ty), self.expression(payload)?));
        }
        self.release_slot(local);
        for (field, (layout, result)) in values.into_iter().enumerate() {
            let address = self.deferred_field_address(local, field);
            self.line(format!("store {layout} {result}, ptr {address}"));
        }
        self.line(format!("store i1 true, ptr %record.pending.{local}"));
        Some(())
    }

    fn new_compact_map(&mut self, length: usize) -> String {
        self.globals.emits_compact_maps = true;
        self.value(format!("call ptr @__vita_aggregate_new(i64 {length})"))
    }

    fn mark_inline_record_fields(&mut self, map: &str) {
        self.globals.emits_inline_record_fields = true;
        self.line(format!("call void @__vita_mark_inline_fields(ptr {map})"));
    }

    fn materialize_record(&mut self, local: usize) {
        let fields = self.deferred_records[&local].clone();
        let pending = self.value(format!("load i1, ptr %record.pending.{local}"));
        let materialize = self.fresh_label();
        let done = self.fresh_label();
        self.conditional(&pending, &materialize, &done);
        self.label(&materialize);
        let map = self.new_compact_map(fields.len());
        let mut has_inline_fields = false;
        for (field, scalar) in fields.into_iter().enumerate() {
            let address = self.deferred_field_address(local, field);
            let bits = scalar.bits();
            let result = self.value(format!("load i{bits}, ptr {address}"));
            let child = if aggregate::can_inline_field(scalar) {
                has_inline_fields = true;
                self.encode_record_field(&result, bits).0
            } else {
                let data = self.widen_cell_data(result, bits);
                self.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 false)"))
            };
            let slot = self.value(format!(
                "call ptr @__vita_aggregate_initial_slot(ptr {map}, i64 {field})"
            ));
            let entry = self.wrap_cell(&child);
            self.line(format!("store {{ ptr, i1 }} {entry}, ptr {slot}"));
        }
        if has_inline_fields {
            self.mark_inline_record_fields(&map);
        }
        self.store_cell(local, &map);
        self.line(format!("store i1 false, ptr %record.pending.{local}"));
        self.branch(&done);
        self.label(&done);
    }

    // An inline pointer has only 63 payload bits. Return the separately
    // allocated cell as a second result for early-exit cleanup where needed.
    fn encode_record_field(&mut self, result: &str, bits: u32) -> (String, Option<String>) {
        if bits < 64 {
            let widened = self.value(format!("zext i{bits} {result} to i64"));
            return (self.encode_inline_field(&widened), None);
        }
        let inline = self.fresh_label();
        let allocate = self.fresh_label();
        let done = self.fresh_label();
        let fits = self.value(format!("icmp sge i64 {result}, 0"));
        self.conditional(&fits, &inline, &allocate);

        self.label(&inline);
        let encoded = self.encode_inline_field(result);
        self.branch(&done);

        self.label(&allocate);
        let data = self.widen_cell_data(result.to_owned(), bits);
        let cell = self.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 false)"));
        self.branch(&done);

        self.label(&done);
        let pointer = self.value(format!(
            "phi ptr [ {encoded}, %{inline} ], [ {cell}, %{allocate} ]"
        ));
        let allocated = self.value(format!(
            "phi ptr [ null, %{inline} ], [ {cell}, %{allocate} ]"
        ));
        (pointer, Some(allocated))
    }

    fn encode_inline_field(&mut self, result: &str) -> String {
        let shifted = self.value(format!("shl i64 {result}, 1"));
        let tagged = self.value(format!("or i64 {shifted}, 1"));
        self.value(format!("inttoptr i64 {tagged} to ptr"))
    }

    fn read_heap_scalar(&mut self, map: &str, field: usize, bits: u32) -> String {
        let result = self.value(format!(
            "call i128 @__vita_read_record_scalar(ptr {map}, i64 {field})"
        ));
        if bits != 128 {
            self.value(format!("trunc i128 {result} to i{bits}"))
        } else {
            result
        }
    }

    fn read_deferred_field(&mut self, local: usize, field: usize, bits: u32) -> String {
        let pending = self.value(format!("load i1, ptr %record.pending.{local}"));
        let from_frame = self.fresh_label();
        let from_heap = self.fresh_label();
        let done = self.fresh_label();
        self.conditional(&pending, &from_frame, &from_heap);

        self.label(&from_frame);
        let address = self.deferred_field_address(local, field);
        let frame_value = self.value(format!("load i{bits}, ptr {address}"));
        self.branch(&done);

        self.label(&from_heap);
        let handle = self.value(format!("load {{ ptr, i1 }}, ptr %slot.{local}"));
        let map = self.cell_pointer(&handle);
        let heap_value = self.read_heap_scalar(&map, field, bits);
        self.branch(&done);

        self.label(&done);
        self.value(format!(
            "phi i{bits} [ {frame_value}, %{from_frame} ], [ {heap_value}, %{from_heap} ]"
        ))
    }

    fn read_heap_record_scalar(
        &mut self,
        cell: &Expression,
        scalar: Scalar,
    ) -> Option<Option<String>> {
        let ExpressionKind::CellRecordField { receiver, field } = &cell.kind else {
            return Some(None);
        };
        let borrowed = aggregate::local(receiver);
        if let Some(local) = borrowed
            && self.deferred_records.contains_key(&local)
        {
            let value = self.read_deferred_field(local, *field, scalar.bits());
            self.release_record_operand(receiver);
            return Some(Some(value));
        }
        let record = match borrowed {
            Some(local) => self.value(format!("load {{ ptr, i1 }}, ptr %slot.{local}")),
            None => self.expression(receiver)?,
        };
        let map = self.cell_pointer(&record);
        let result = if *field == 0 && matches!(receiver.ty, Type::CellEnum { .. }) {
            self.enum_tag(&map)
        } else {
            self.read_heap_scalar(&map, *field, scalar.bits())
        };

        if borrowed.is_some() {
            self.release_record_operand(receiver);
        } else {
            self.release_reference(&map, &receiver.ty);
        }
        Some(Some(result))
    }

    fn update_record_field(
        &mut self,
        local: usize,
        field: usize,
        value: &Expression,
        compound: Option<Binary>,
        span: Span,
    ) -> Option<()> {
        let scalar = self.records[&local][field];
        let layout = ty(&Type::Scalar(scalar));
        let address = self.record_address(local, field);
        let left = compound.map(|_| self.value(format!("load {layout}, ptr {address}")));
        let right = self.expression(value)?;
        let result = if let Some(operation) = compound {
            self.arithmetic(operation, &left.unwrap(), &right, scalar, span)
        } else {
            right
        };
        self.line(format!("store {layout} {result}, ptr {address}"));
        Some(())
    }

    fn packed_read_width(&self, scalar: Scalar) -> Option<u32> {
        let width = packed_width(scalar)?;
        (scalar == PACKED_I32 || self.globals.extended_packed).then_some(width)
    }

    fn written_row(&self, ty: &Type, span: Span) -> Option<row_layout::Leaves> {
        if matches!(ty, Type::CellArray(element, _) if matches!(element.as_ref(), Type::Cell(scalar) if
            !scalar.managed_bytes() && *scalar != PACKED_I32))
        {
            self.globals
                .written_rows
                .get(&(self.function_index, span))
                .copied()
        } else {
            None
        }
    }

    fn packed_literal_array(&mut self, elements: &[Expression]) -> Option<String> {
        let (scalar, _) = packed_literal(elements.first()?)?;
        let width = self.packed_read_width(scalar)?;
        let values = elements
            .iter()
            .map(|element| {
                let (actual, value) = packed_literal(element)?;
                (actual == scalar).then_some(value)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(self.build_packed_array(width, values, &elements.len().to_string(), false))
    }

    fn build_packed_array(
        &mut self,
        width: u32,
        values: Vec<i64>,
        length: &str,
        repeat: bool,
    ) -> String {
        let constant = (width, values);
        let literal = self
            .globals
            .packed_arrays
            .iter()
            .position(|previous| previous == &constant)
            .unwrap_or_else(|| {
                let index = self.globals.packed_arrays.len();
                self.globals.packed_arrays.push(constant);
                index
            });
        let operation = if repeat { "repeat" } else { "new" };
        let backing = if width == 32 { "array" } else { "wide_array" };
        let stride = if width == 32 { "" } else { ", i64 8" };
        let array = self.value(format!(
            "call ptr @__vita_packed_{backing}_{operation}(ptr @.vita.packed.{literal}, i64 {length}{stride})"
        ));
        self.wrap_cell(&array)
    }

    // The outer option reports whether evaluation can continue. The inner
    // option selects between the packed read and the ordinary cell read.
    fn read_packed_array(&mut self, cell: &Expression, width: u32) -> Option<Option<String>> {
        match &cell.kind {
            ExpressionKind::CellArrayIndex { array, index } => {
                let value = self.expression(array)?;
                let pointer = self.cell_pointer(&value);
                self.track_reference(&pointer, &array.ty);
                let at = self.expression(index)?;
                if !matches!(array.kind, ExpressionKind::Local(slot) if self.index_is_guarded(slot, index))
                {
                    self.check_array_index(&pointer, &at, index.span);
                }
                let result = self.value(format!(
                    "call i{width} @__vita_array_read_i{width}(ptr {pointer}, i64 {at})"
                ));
                self.release_reference(&pointer, &array.ty);
                Some(Some(result))
            }
            ExpressionKind::ReleaseCells { value, locals } => {
                let Some(result) = self.read_packed_array(value, width)? else {
                    return Some(None);
                };
                self.release_cells(locals);
                Some(Some(result))
            }
            _ => Some(None),
        }
    }

    fn project_path<'a>(
        &mut self,
        pointer: &str,
        path: impl IntoIterator<Item = PathProjection<'a>>,
    ) -> Option<(String, ProjectedPath)> {
        let projected = self.path_coordinates(pointer, path, true)?;
        let index = projected.offsets.last().expect("checked nonempty path");
        let selected = self.array_cell(&projected.parent, index);
        self.line(format!("call void @__vita_cell_retain(ptr {selected})"));
        self.release_path_parent(&projected);
        if projected.snapshots.len() > 1 {
            self.forget_map(&projected.parent);
        }
        Some((selected, projected))
    }

    fn array_cell(&mut self, pointer: &str, index: &str) -> String {
        let slot = self.value(format!(
            "call ptr @__vita_array_at(ptr {pointer}, i64 {index})"
        ));
        self.value(format!("load ptr, ptr {slot}"))
    }

    fn indexed_cell(&mut self, pointer: &str, index: &str) -> String {
        let slot = self.value(format!(
            "call ptr @__vita_index_at(ptr {pointer}, i64 {index})"
        ));
        self.value(format!("load ptr, ptr {slot}"))
    }

    fn replace_shared_map(&mut self, old: &str, new: &str, layout: &Type, span: Span) {
        if layout.contains_recursive_map() {
            self.globals.map_cycle_check = true;
            let cyclic = self.value(format!(
                "call i1 @__vita_map_contains_map(ptr {new}, ptr {old})"
            ));
            let valid = self.value(format!("xor i1 {cyclic}, true"));
            self.guard(&valid, layout.shared_cycle_failure(), span);
        }
        self.line(format!(
            "call void @__vita_map_replace_contents(ptr {old}, ptr {new})"
        ));
    }

    fn empty_array(&mut self, element: &Type) -> String {
        let rank = element.array_dimensions().count();
        let empty = self.value(format!("call ptr @__vita_empty_array_new(i64 {rank})"));
        for (axis, extent) in element.array_dimensions().enumerate() {
            let slot = self.value(format!(
                "call ptr @__vita_empty_extent_at(ptr {empty}, i64 {axis})"
            ));
            self.line(format!("store i64 {}, ptr {slot}", extent.unwrap_or(0)));
        }
        empty
    }

    fn check_array_shape(&mut self, left: &str, right: &str, depth: usize, span: Span) {
        let valid = self.value(format!(
            "call i1 @__vita_array_same_shape(ptr {left}, ptr {right}, i64 {depth})"
        ));
        self.guard(&valid, FailureKind::ArrayLength, span);
    }

    // The caller owns the root. Pin each projected parent while later indices
    // execute because an alias may replace the mapping that owns it.
    fn path_coordinates<'a>(
        &mut self,
        pointer: &str,
        path: impl IntoIterator<Item = PathProjection<'a>>,
        snapshot: bool,
    ) -> Option<ProjectedPath> {
        let mut parent = pointer.to_string();
        let mut offsets = Vec::new();
        let mut snapshots = Vec::new();
        let path: Vec<_> = path.into_iter().collect();
        let snapshot = snapshot
            || path.iter().skip(1).any(|projection| match projection {
                PathProjection::Index(index) => may_replace_map(index),
                PathProjection::Field(_) => false,
            });
        let mut path = path.into_iter().peekable();
        while let Some(projection) = path.next() {
            let index = match projection {
                PathProjection::Field(field) => field.to_string(),
                PathProjection::Index(index) => {
                    let at = self.expression(index)?;
                    self.check_array_index(&parent, &at, index.span);
                    at
                }
            };
            if snapshot {
                let length = self.value(format!("call i64 @__vita_array_length(ptr {parent})"));
                let snapshot = self.value(format!(
                    "call ptr @__vita_array_slice(ptr {parent}, i64 0, i64 {length}, i64 0)"
                ));
                self.track_map(&snapshot);
                snapshots.push(snapshot);
            }
            if path.peek().is_some() {
                let child = self.array_cell(&parent, &index);
                if snapshot {
                    self.line(format!("call void @__vita_cell_retain(ptr {child})"));
                    self.track_map(&child);
                    if !offsets.is_empty() {
                        self.forget_map(&parent);
                        self.line(format!("call void @__vita_array_release(ptr {parent})"));
                    }
                }
                parent = child;
            }
            offsets.push(index);
        }
        Some(ProjectedPath {
            parent,
            offsets,
            snapshots,
        })
    }

    fn release_path_parent(&mut self, projected: &ProjectedPath) {
        if projected.snapshots.len() > 1 {
            let parent = &projected.parent;
            self.line(format!("call void @__vita_array_release(ptr {parent})"));
        }
    }

    fn release_path_snapshots(&mut self, projected: &ProjectedPath) {
        for snapshot in projected.snapshots.iter().rev() {
            self.line(format!("call void @__vita_array_release(ptr {snapshot})"));
        }
    }

    fn pin_path_cell(&mut self, parent: &str, index: &str) -> String {
        let cell = self.array_cell(parent, index);
        self.line(format!("call void @__vita_cell_retain(ptr {cell})"));
        cell
    }

    fn detach_projected_path(
        &mut self,
        root: &str,
        projected: &ProjectedPath,
        replace: &mut impl FnMut(&mut Self, &str) -> String,
    ) -> String {
        if projected.snapshots.is_empty() {
            self.detach_path(root, &projected.offsets, replace)
        } else {
            self.line(format!("call void @__vita_array_release(ptr {root})"));
            let mut replacement = None;
            for (map, index) in projected.snapshots.iter().zip(&projected.offsets).rev() {
                let slot = self.value(format!(
                    "call ptr @__vita_map_unique_at(ptr {map}, i64 {index})"
                ));
                let child = self.value(format!("load ptr, ptr {slot}"));
                let changed = if let Some(replacement) = replacement {
                    self.line(format!("call void @__vita_array_release(ptr {child})"));
                    replacement
                } else {
                    replace(self, &child)
                };
                self.line(format!("store ptr {changed}, ptr {slot}"));
                replacement = Some(map.clone());
            }
            replacement.expect("checked nonempty path")
        }
    }

    fn update_deferred_field(
        &mut self,
        local: usize,
        field: usize,
        value: &Expression,
        compound: Option<Binary>,
        shared: bool,
        span: Span,
    ) -> Option<()> {
        let pending = self.value(format!("load i1, ptr %record.pending.{local}"));
        let frame = self.fresh_label();
        let heap = self.fresh_label();
        let done = self.fresh_label();
        self.conditional(&pending, &frame, &heap);

        self.label(&frame);
        let scalar = self.deferred_records[&local][field];
        let bits = scalar.bits();
        let address = self.deferred_field_address(local, field);
        let left = compound.map(|_| self.value(format!("load i{bits}, ptr {address}")));
        let right = self.expression(value)?;
        let updated = match (compound, left) {
            (Some(operation), Some(left)) => {
                self.arithmetic(operation, &left, &right, scalar, span)
            }
            _ => right,
        };
        self.line(format!("store i{bits} {updated}, ptr {address}"));
        self.branch(&done);

        self.label(&heap);
        self.update_path(
            local,
            [PathProjection::Field(field)],
            value,
            compound,
            shared,
            span,
        )?;
        self.branch(&done);

        self.label(&done);
        Some(())
    }

    fn rebind_scalar_element(
        &mut self,
        local: usize,
        index: &Expression,
        payload: &Expression,
    ) -> Option<()> {
        let root = self.load_owned_cell(local);
        let pointer = self.cell_pointer(&root);
        self.track_map(&pointer);
        let projected = self.path_coordinates(&pointer, [PathProjection::Index(index)], false)?;
        let index = &projected.offsets[0];
        let right = self.expression(payload)?;
        let data = self.widen_cell_data(right, payload.ty.scalar()?.bits());
        let layout = self.function.locals[local].ty.clone();
        self.commit_update(
            local,
            &root,
            false,
            |emitter| {
                let cell = emitter.array_cell(&pointer, index);
                emitter.write_cell_data(&cell, &data);
                emitter.release_reference(&pointer, &layout);
            },
            |emitter| {
                let updated = emitter.write_map_scalar(&pointer, index, &data);
                emitter.store_cell(local, &updated);
            },
        );
        Some(())
    }

    fn write_map_scalar(&mut self, map: &str, index: &str, data: &str) -> String {
        self.value(format!(
            "call ptr @__vita_map_write_scalar(ptr {map}, i64 {index}, i128 {data})"
        ))
    }

    fn update_path<'a>(
        &mut self,
        local: usize,
        path: impl IntoIterator<Item = PathProjection<'a>>,
        value: &Expression,
        compound: Option<Binary>,
        shared: bool,
        span: Span,
    ) -> Option<()> {
        let path: Vec<_> = path.into_iter().collect();
        let field = match path.last() {
            Some(PathProjection::Field(field)) => Some(*field),
            _ => None,
        };
        let borrow = self.globals.native_proofs
            && shared
            && borrowed_load::stable_operand(value)
            && path.iter().all(|step| match step {
                PathProjection::Field(_) => true,
                PathProjection::Index(index) => borrowed_load::stable_operand(index),
            });
        if borrow
            && self
                .write_reused_boxed_path(local, &path, value, compound, span)
                .is_some()
        {
            return Some(());
        }
        let array = if borrow {
            self.load_cell_handle(local)
        } else {
            self.load_owned_cell(local)
        };
        let pointer = self.cell_pointer(&array);
        if !borrow {
            self.track_map(&pointer);
        }
        let rhs_effect = may_replace_map(value);
        let projected =
            if borrow && let Some((parent, index)) = self.reused_write_coordinates(local, &path) {
                ProjectedPath {
                    parent,
                    offsets: vec![index],
                    snapshots: Vec::new(),
                }
            } else {
                self.path_coordinates(&pointer, path, rhs_effect && !shared)?
            };
        let parent = &projected.parent;
        let index = projected.offsets.last().expect("checked nonempty path");
        let scalar = value.ty.scalar().unwrap();
        let left = compound.map(|_| {
            if let Some(field) = field
                && self.globals.compact_aggregates
                && !scalar.managed_bytes()
            {
                self.read_heap_scalar(parent, field, scalar.bits())
            } else if let Some(width) = self.packed_read_width(scalar) {
                self.value(format!(
                    "call i{width} @__vita_array_read_i{width}(ptr {parent}, i64 {index})"
                ))
            } else {
                let cell = self.array_cell(parent, index);
                self.read_cell_data(&cell, scalar.bits())
            }
        });
        let selected = rhs_effect.then(|| self.pin_path_cell(parent, index));
        if let Some(selected) = &selected {
            self.track_reference(selected, &Type::Cell(scalar));
        }
        let right = self.expression(value)?;
        let result = match compound {
            Some(operation) => self.arithmetic(operation, &left.unwrap(), &right, scalar, span),
            None => right,
        };
        let data = self.widen_cell_data(result, scalar.bits());
        let layout = self.function.locals[local].ty.clone();
        self.commit_update(
            local,
            &array,
            shared,
            |emitter| {
                let cell = selected
                    .clone()
                    .unwrap_or_else(|| emitter.array_cell(parent, index));
                emitter.write_cell_data(&cell, &data);
                if selected.is_some() {
                    emitter.release_reference(&cell, &Type::Cell(scalar));
                }
                emitter.release_path_snapshots(&projected);
                emitter.release_path_parent(&projected);
                if !borrow {
                    emitter.release_reference(&pointer, &layout);
                }
            },
            |emitter| {
                if let Some(selected) = &selected {
                    emitter.release_reference(selected, &Type::Cell(scalar));
                }
                emitter.release_path_parent(&projected);
                if compound.is_some()
                    && field.is_none()
                    && emitter.globals.extended_packed
                    && emitter.packed_read_width(scalar).is_some()
                    && projected.snapshots.is_empty()
                {
                    // The old value was read before evaluating the RHS. Only
                    // an ordinary write can replace the selected cell with bits.
                    let (at, parents) = projected.offsets.split_last().unwrap();
                    let updated = if parents.is_empty() {
                        emitter.write_map_scalar(&pointer, at, &data)
                    } else {
                        emitter.detach_path(&pointer, parents, &mut |emitter, parent| {
                            emitter.write_map_scalar(parent, at, &data)
                        })
                    };
                    emitter.store_cell(local, &updated);
                    return;
                }
                let updated =
                    emitter.detach_projected_path(&pointer, &projected, &mut |emitter, child| {
                        if emitter.packed_read_width(scalar).is_some() {
                            emitter.value(format!(
                                "call ptr @__vita_cell_update_path(ptr {child}, i128 {data})"
                            ))
                        } else {
                            emitter.value(format!(
                                "call ptr @__vita_cell_update(ptr {child}, i1 false, i128 {data})"
                            ))
                        }
                    });
                emitter.store_cell(local, &updated);
            },
        );
        Some(())
    }

    fn detach_path(
        &mut self,
        current: &str,
        offsets: &[String],
        replace: &mut impl FnMut(&mut Self, &str) -> String,
    ) -> String {
        let updated = self.value(format!("call ptr @__vita_map_unique(ptr {current})"));
        let (first, rest) = offsets.split_first().expect("checked nonempty path");
        let slot = self.value(format!(
            "call ptr @__vita_map_unique_at(ptr {updated}, i64 {first})"
        ));
        let child = self.value(format!("load ptr, ptr {slot}"));
        let replacement = if rest.is_empty() {
            replace(self, &child)
        } else {
            self.detach_path(&child, rest, replace)
        };
        self.line(format!("store ptr {replacement}, ptr {slot}"));
        updated
    }

    fn commit_update(
        &mut self,
        local: usize,
        reference: &str,
        shared: bool,
        write_shared: impl FnOnce(&mut Self),
        write_ordinary: impl FnOnce(&mut Self),
    ) {
        if shared {
            write_shared(self);
            return;
        }
        let permission = self.value(format!("extractvalue {{ ptr, i1 }} {reference}, 1"));
        let update_shared = self.fresh_label();
        let update_ordinary = self.fresh_label();
        let done = self.fresh_label();
        self.conditional(&permission, &update_shared, &update_ordinary);
        self.label(&update_shared);
        write_shared(self);
        self.branch(&done);
        self.label(&update_ordinary);
        self.release_slot(local);
        write_ordinary(self);
        self.branch(&done);
        self.label(&done);
    }

    fn widen_cell_data(&mut self, value: String, bits: u32) -> String {
        if bits == 128 {
            value
        } else {
            self.value(format!("zext i{bits} {value} to i128"))
        }
    }

    fn push_cell_scope(&mut self, block: &Block) {
        self.cell_scopes.push(
            block
                .locals
                .iter()
                .rev()
                .copied()
                .filter(|&local| owns_local(&self.function.locals[local].ty))
                .collect(),
        );
    }

    fn pop_cell_scope(&mut self) {
        let locals = self.cell_scopes.pop().unwrap();
        if !self.terminated {
            self.release_cells(&locals);
        }
    }

    fn block(&mut self, block: &Block) {
        self.push_cell_scope(block);
        self.block_statements(block, None);
        self.pop_cell_scope();
    }

    fn block_statements(&mut self, block: &Block, tail: Option<&Expression>) -> Option<String> {
        self.path_reuse.reset();
        let mut statements = block.statements.as_slice();
        while !statements.is_empty() {
            if self.terminated {
                break;
            }
            if tail.is_none() && sparse_copy::emit(self, block, statements) {
                break;
            }
            if let ([init], Some(variant)) = (statements, tail)
                && let Some(plan) = self.local_enum_plan(init, variant)
            {
                self.path_reuse.reset();
                return self.emit_local_enum(plan);
            }
            if self.coalesce_enum_statements(statements) {
                self.path_reuse.reset();
                statements = &statements[2..];
                continue;
            }
            let gpu_joined = gpu_pointwise::emit(self, &statements[0]);
            let cpu_statements = if gpu_joined.is_some() {
                &statements[..1]
            } else {
                statements
            };
            let (count, joined) = match dense_loops::emit(self, cpu_statements) {
                Some((count, joined)) => (count, Some(joined)),
                None => (1, None),
            };
            let (checked, remaining) = statements.split_at(count);
            let start = block.statements.len() - statements.len();
            for (index, statement) in checked.iter().enumerate() {
                let depth = self.temporaries.len();
                if self.globals.native_proofs && self.worker.is_none() {
                    self.path_reuse.begin(statement);
                }
                self.statement_in_block(statement, &block.statements[..start + index]);
                self.path_reuse.end(statement);
                self.temporaries.truncate(depth);
            }
            if let Some(joined) = joined {
                self.branch(&joined);
                self.label(&joined);
            }
            if let Some(joined) = gpu_joined {
                self.branch(&joined);
                self.label(&joined);
                self.path_reuse.reset();
            }
            statements = remaining;
        }
        self.path_reuse.reset();
        if self.terminated {
            None
        } else {
            tail.and_then(|value| self.expression(value))
        }
    }

    fn coalesce_enum_statements(&mut self, statements: &[Statement]) -> bool {
        let [init, consumer, ..] = statements else {
            return false;
        };
        let (variant, dest) = match consumer {
            Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                (value, Some(*local))
            }
            Statement::Return(value) => (value, None),
            _ => return false,
        };
        let Some(plan) = self.local_enum_plan(init, variant) else {
            return false;
        };
        if let Some(result) = self.emit_local_enum(plan) {
            if let Some(dest) = dest {
                self.store_local_result(dest, variant, &result);
            } else {
                self.return_value(&result);
            }
        }
        true
    }

    fn local_enum_plan<'a>(
        &self,
        init: &'a Statement,
        variant: &Expression,
    ) -> Option<aggregate::EnumPayload<'a>> {
        if !self.globals.compact_aggregates {
            return None;
        }
        let plan = aggregate::enum_payload(init, variant)?;
        let local = plan.local;
        if self.function.locals[local].drop.is_some()
            || self.records.contains_key(&local)
            || self.deferred_records.contains_key(&local)
            || self.reusable_records.contains_key(&local)
        {
            return None;
        }
        Some(plan)
    }

    fn emit_local_enum(&mut self, plan: aggregate::EnumPayload<'_>) -> Option<String> {
        let depth = self.temporaries.len();
        let result = self.coalesced_enum(plan.literal, plan.header);
        self.temporaries.truncate(depth);
        if result.is_some() {
            self.release_slot(plan.local);
        }
        result
    }

    fn store_local_result(&mut self, local: usize, value: &Expression, result: &str) {
        if owns_local(&value.ty) {
            self.release_slot(local);
        }
        self.line(format!(
            "store {} {result}, ptr %slot.{local}",
            ty(&value.ty)
        ));
        if self.function.locals[local].drop.is_some() {
            self.line(format!("store i1 true, ptr %flag.{local}"));
        }
    }

    fn statement(&mut self, statement: &Statement) -> Option<()> {
        self.statement_in_block(statement, &[])
    }

    fn statement_in_block(&mut self, statement: &Statement, preceding: &[Statement]) -> Option<()> {
        match statement {
            Statement::Drop(local) => self.drop(*local),
            Statement::ReleaseCell(local) => self.release_slot(*local),
            Statement::Initialize { local, value } if self.records.contains_key(local) => {
                for (field, payload) in aggregate::initializer(value)
                    .unwrap()
                    .into_iter()
                    .enumerate()
                {
                    self.update_record_field(*local, field, payload, None, payload.span)?;
                }
            }
            Statement::Initialize { local, value } if self.deferred_records.contains_key(local) => {
                self.initialize_deferred_record(*local, value)?;
            }
            Statement::Initialize { local, .. } if self.dense_arrays.contains_key(local) => {
                self.initialize_dense_array(*local);
            }
            Statement::Assign { local, value }
                if self.reusable_records.contains_key(local)
                    && let Some(constructor) = aggregate::record_constructor(value) =>
            {
                let ExpressionKind::CellRecordNew(fields) = &constructor.kind else {
                    unreachable!("verified fresh record constructor");
                };
                let depth = self.temporaries.len();
                let result = self.managed_aggregate(constructor, fields, Some(*local))?;
                self.temporaries.truncate(depth);
                self.line(format!("store {{ ptr, i1 }} {result}, ptr %slot.{local}"));
            }
            Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                let result = self.expression(value)?;
                self.store_local_result(*local, value, &result);
            }
            Statement::CellUpdate {
                local,
                value,
                shared,
            } => {
                let cell = self.load_owned_cell(*local);
                let pointer = self.cell_pointer(&cell);
                self.track_reference(&pointer, &self.function.locals[*local].ty);
                let result = self.expression(value)?;
                let data = self.widen_cell_data(result, value.ty.scalar().unwrap().bits());
                let layout = self.function.locals[*local].ty.clone();
                let captured = if self.globals.compact_aggregates
                    && self.worker.is_none()
                    && !*shared
                    && borrowed_load::stable_operand(value)
                {
                    aggregate::captured_field(preceding, *local, value.ty.scalar()?).filter(
                        |field| {
                            !self.records.contains_key(&field.root)
                                && !self.deferred_records.contains_key(&field.root)
                        },
                    )
                } else {
                    None
                };
                self.commit_update(
                    *local,
                    &cell,
                    *shared,
                    |emitter| {
                        emitter.write_cell_data(&pointer, &data);
                        emitter.release_reference(&pointer, &layout);
                    },
                    |emitter| {
                        if let Some(field) = captured {
                            let handle = emitter.load_cell_handle(field.root);
                            let root = emitter.cell_pointer(&handle);
                            let record = if field.in_enum {
                                let slot = emitter.value(format!(
                                    "call ptr @__vita_aggregate_initial_slot(ptr {root}, i64 1)"
                                ));
                                emitter.value(format!("load ptr, ptr {slot}"))
                            } else {
                                root
                            };
                            emitter.globals.emits_inline_record_fields = true;
                            emitter.line(format!(
                                "call void @__vita_detach_record_scalar(ptr {record}, i64 {}, ptr {pointer})",
                                field.field
                            ));
                        }
                        let updated = emitter.value(format!(
                            "call ptr @__vita_cell_update(ptr {pointer}, i1 false, i128 {data})"
                        ));
                        emitter.store_cell(*local, &updated);
                    },
                );
            }
            Statement::CellArrayUpdate {
                local,
                index,
                value,
                compound,
                shared,
                span,
            } => {
                if self.worker.as_ref().is_some_and(|w| w.journals(*local)) {
                    return parallel_map::store(self, *local, index, value, *compound, *span);
                }
                if self.dense_arrays.contains_key(local) {
                    return self.dense_array_update(*local, index, value, *compound, *span);
                }
                self.update_path(
                    *local,
                    [PathProjection::Index(index)],
                    value,
                    *compound,
                    *shared,
                    *span,
                )?;
            }
            Statement::CellPathRebind {
                local,
                path,
                value,
                dynamic_shape_depth,
                shared,
                span,
            } => {
                if self.worker.as_ref().is_some_and(|w| w.journals(*local)) {
                    let [CellProjection::Index(index)] = path.as_slice() else {
                        unreachable!("verified scalar projection")
                    };
                    return parallel_map::store(
                        self,
                        *local,
                        index,
                        dense_array::fresh_element(value)?,
                        None,
                        *span,
                    );
                }
                if self.dense_arrays.contains_key(local) {
                    let [CellProjection::Index(index)] = path.as_slice() else {
                        unreachable!("dense array rebind must have one index");
                    };
                    let value = dense_array::fresh_element(value)
                        .expect("dense array rebind must create a fresh primitive cell");
                    return self.dense_array_update(*local, index, value, None, *span);
                }
                if self.records.contains_key(local) {
                    let [CellProjection::Field(field)] = path.as_slice() else {
                        unreachable!("verified record projection")
                    };
                    let ExpressionKind::CellNew(payload) = &value.kind else {
                        unreachable!("verified fresh field")
                    };
                    return self.update_record_field(*local, *field, payload, None, *span);
                }
                if self.deferred_records.contains_key(local)
                    && let [CellProjection::Field(field)] = path.as_slice()
                    && let ExpressionKind::CellNew(payload) = &value.kind
                    && borrowed_load::stable_operand(payload)
                {
                    return self
                        .update_deferred_field(*local, *field, payload, None, *shared, *span);
                }
                if self.globals.extended_packed
                    && let Some((_, index, payload)) = leaf_scan::plain_store(statement)
                    && !may_replace_map(payload)
                    && self.packed_read_width(payload.ty.scalar()?).is_some()
                {
                    return self.rebind_scalar_element(*local, index, payload);
                }
                let root = self.load_owned_cell(*local);
                let pointer = self.cell_pointer(&root);
                self.track_map(&pointer);
                if path.is_empty() {
                    debug_assert!(*shared && is_cell_map(&value.ty));
                    let replacement = self.expression(value)?;
                    let new = self.cell_pointer(&replacement);
                    if *dynamic_shape_depth != 0 {
                        self.check_array_shape(&pointer, &new, *dynamic_shape_depth, *span);
                    }
                    self.replace_shared_map(&pointer, &new, &value.ty, *span);
                    self.release_reference(&new, &value.ty);
                    self.release_reference(&pointer, &value.ty);
                    return Some(());
                }
                let rhs_effect = may_replace_map(value);
                let projected = self.path_coordinates(
                    &pointer,
                    path.iter().map(path_projection),
                    rhs_effect && !shared,
                )?;
                let parent = &projected.parent;
                let index = projected
                    .offsets
                    .last()
                    .expect("checked nonempty rebind path");
                let selected = (is_cell_map(&value.ty) || rhs_effect)
                    .then(|| self.pin_path_cell(parent, index));
                if let Some(selected) = &selected {
                    self.track_reference(selected, &value.ty);
                }
                let replacement = self.expression(value)?;
                let new = self.cell_pointer(&replacement);
                if *dynamic_shape_depth != 0 {
                    let old = selected.as_ref().expect("captured array for shape check");
                    self.check_array_shape(old, &new, *dynamic_shape_depth, *span);
                }
                self.commit_update(
                    *local,
                    &root,
                    *shared,
                    |emitter| {
                        let old = selected
                            .clone()
                            .unwrap_or_else(|| emitter.array_cell(parent, index));
                        if let Type::Cell(scalar) = value.ty {
                            let data = emitter.read_cell_data(&new, scalar.bits());
                            if scalar.managed_bytes() {
                                emitter.retain_text(&data);
                            }
                            let data = emitter.widen_cell_data(data, scalar.bits());
                            emitter.write_cell_data(&old, &data);
                        } else {
                            emitter.replace_shared_map(&old, &new, &value.ty, *span);
                        }
                        if selected.is_some() {
                            emitter.release_reference(&old, &value.ty);
                        }
                        emitter.release_reference(&new, &value.ty);
                        emitter.release_path_snapshots(&projected);
                        emitter.release_path_parent(&projected);
                        emitter.release_reference(&pointer, &emitter.function.locals[*local].ty);
                    },
                    |emitter| {
                        if let Some(selected) = &selected {
                            emitter.release_reference(selected, &value.ty);
                        }
                        emitter.release_path_parent(&projected);
                        let updated = emitter.detach_projected_path(
                            &pointer,
                            &projected,
                            &mut |emitter, child| {
                                emitter.release_reference(child, &value.ty);
                                new.clone()
                            },
                        );
                        emitter.store_cell(*local, &updated);
                    },
                );
            }
            Statement::CellPathUpdate {
                local,
                path,
                value,
                compound,
                shared,
                span,
            } => {
                if self.worker.as_ref().is_some_and(|w| w.journals(*local)) {
                    let [CellProjection::Index(index)] = path.as_slice() else {
                        unreachable!("verified scalar projection")
                    };
                    return parallel_map::store(self, *local, index, value, *compound, *span);
                }
                if self.dense_arrays.contains_key(local) {
                    let [CellProjection::Index(index)] = path.as_slice() else {
                        unreachable!("dense array update must have one index");
                    };
                    return self.dense_array_update(*local, index, value, *compound, *span);
                }
                if self.records.contains_key(local) {
                    let [CellProjection::Field(field)] = path.as_slice() else {
                        unreachable!("verified record projection")
                    };
                    return self.update_record_field(*local, *field, value, *compound, *span);
                }
                if self.deferred_records.contains_key(local)
                    && let [CellProjection::Field(field)] = path.as_slice()
                    && borrowed_load::stable_operand(value)
                {
                    return self
                        .update_deferred_field(*local, *field, value, *compound, *shared, *span);
                }
                self.update_path(
                    *local,
                    path.iter().map(path_projection),
                    value,
                    *compound,
                    *shared,
                    *span,
                )?;
            }
            Statement::Store {
                slice,
                index,
                value,
                compound,
                span,
            } => {
                let slice_value = self.expression(slice)?;
                let index = self.expression(index)?;
                let length = self.value(format!("extractvalue {{ ptr, i64 }} {slice_value}, 1"));
                let valid = self.value(format!("icmp ult i64 {index}, {length}"));
                self.guard(&valid, FailureKind::Bounds, slice.span);
                let pointer = self.value(format!("extractvalue {{ ptr, i64 }} {slice_value}, 0"));
                let element = ty(&value.ty);
                let address = self.value(format!(
                    "getelementptr {element}, ptr {pointer}, i64 {index}"
                ));
                let right = self.expression(value)?;
                let stored = match compound {
                    None => right,
                    Some(operation) => {
                        let left = self.value(format!("load {element}, ptr {address}"));
                        self.arithmetic(
                            *operation,
                            &left,
                            &right,
                            value.ty.scalar().unwrap(),
                            *span,
                        )
                    }
                };
                self.line(format!("store {element} {stored}, ptr {address}"));
            }
            Statement::SetField {
                local,
                field,
                value,
                compound,
                span,
            } => {
                let right = self.expression(value)?;
                let aggregate = ty(&self.function.locals[*local].ty);
                let element = ty(&value.ty);
                let address = self.value(format!(
                    "getelementptr inbounds {aggregate}, ptr %slot.{local}, i32 0, i32 {field}"
                ));
                let stored = match compound {
                    None => right,
                    Some(operation) => {
                        let left = self.value(format!("load {element}, ptr {address}"));
                        self.arithmetic(
                            *operation,
                            &left,
                            &right,
                            value.ty.scalar().unwrap(),
                            *span,
                        )
                    }
                };
                self.line(format!("store {element} {stored}, ptr {address}"));
            }
            Statement::Return(value) => {
                // A method still returns its receiver through the writeback ABI.
                let receiver = self.function.receiver.then(|| self.function.parameters[0]);
                let taken = self
                    .globals
                    .native_proofs
                    .then(|| self.take_last_local(value, |slot| Some(slot) != receiver))
                    .flatten();
                let result = match taken {
                    Some((_, owned)) => owned,
                    None => self.expression(value)?,
                };
                self.return_value(&result);
            }
            Statement::Evaluate(value) => {
                let result = self.expression(value)?;
                if is_owned_cell(&value.ty) {
                    self.release_cell(&result, &value.ty);
                } else if is_managed_bytes(&value.ty) {
                    self.release_text(&result);
                }
            }
            Statement::Match { value, arms } => {
                let aggregate = self.expression(value)?;
                let map = matches!(value.ty, Type::CellEnum { .. } | Type::CellNominal(_));
                let (layout, slots, offsets, tag_type, tag) = if map {
                    let pointer = self.cell_pointer(&aggregate);
                    let tag = self.enum_tag(&pointer);
                    (pointer, Vec::new(), Vec::new(), "i64", tag)
                } else {
                    let layout = ty(&value.ty);
                    let (slots, offsets) = value.ty.enum_layout();
                    let tag = self.value(format!("extractvalue {layout} {aggregate}, 0"));
                    (layout, slots, offsets, "i32", tag)
                };
                let merge = self.fresh_label();
                let labels = arms.iter().map(|_| self.fresh_label()).collect::<Vec<_>>();
                let default = arms
                    .iter()
                    .position(|arm| arm.variant.is_none())
                    .map_or_else(
                        || labels[arms.len() - 1].clone(),
                        |index| labels[index].clone(),
                    );
                let cases = arms
                    .iter()
                    .zip(&labels)
                    .filter_map(|(arm, label)| {
                        arm.variant
                            .map(|variant| format!("{tag_type} {variant}, label %{label}"))
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                self.line(format!(
                    "switch {tag_type} {tag}, label %{default} [ {cases} ]"
                ));
                self.terminated = true;
                let mut all_return = true;
                for (arm, label) in arms.iter().zip(&labels) {
                    self.label(label);
                    if map {
                        if let [Some(local)] = arm.bindings.as_slice() {
                            let field = self.consume_record_field(&layout, 1);
                            self.store_cell(*local, &field);
                        } else {
                            self.release_reference(&layout, &value.ty);
                        }
                    } else if let Some(variant) = arm.variant {
                        for (position, binding) in arm.bindings.iter().enumerate() {
                            if let Some(local) = binding {
                                let slot = offsets[variant] + position;
                                let field = self.value(format!(
                                    "extractvalue {layout} {aggregate}, {}",
                                    slot + 1
                                ));
                                self.line(format!(
                                    "store i{} {field}, ptr %slot.{local}",
                                    slots[slot].bits()
                                ));
                            }
                        }
                    }
                    self.block(&arm.body);
                    if !self.terminated {
                        all_return = false;
                        self.branch(&merge);
                    }
                }
                if all_return {
                    self.terminated = true;
                } else {
                    self.label(&merge);
                }
            }
            Statement::Print { value, newline } => {
                let result = self.expression(value)?;
                let Type::Scalar(scalar) = value.ty else {
                    unreachable!("checked print operand")
                };
                if let Some(printer) = self.globals.scalar_printer(scalar) {
                    self.line(format!("call void {printer}(i{} {result})", scalar.bits()));
                    if scalar == Scalar::Str {
                        self.release_text(&result);
                    }
                } else if self.globals.freestanding {
                    if scalar == Scalar::Bool {
                        self.line(format!("call void @__vita_print_bool(i1 {result})"));
                    } else {
                        let bits = scalar.bits();
                        let wide = if bits < 64 {
                            let extension = if scalar.signed() { "sext" } else { "zext" };
                            self.value(format!("{extension} i{bits} {result} to i64"))
                        } else {
                            result
                        };
                        self.line(format!(
                            "call void @__vita_print_integer(i64 {wide}, i1 {})",
                            scalar.signed()
                        ));
                    }
                } else if scalar == Scalar::Bool {
                    let true_text = self.globals.text("true");
                    let false_text = self.globals.text("false");
                    let text = self.value(format!(
                        "select i1 {result}, ptr {true_text}, ptr {false_text}"
                    ));
                    let format = self.globals.text("%s");
                    self.value(format!(
                        "call i32 (ptr, ...) @printf(ptr {format}, ptr {text})"
                    ));
                } else {
                    let bits = scalar.bits();
                    let wide = if bits < 64 {
                        let extension = if scalar.signed() { "sext" } else { "zext" };
                        self.value(format!("{extension} i{bits} {result} to i64"))
                    } else {
                        result
                    };
                    let format = self
                        .globals
                        .text(if scalar.signed() { "%lld" } else { "%llu" });
                    self.value(format!(
                        "call i32 (ptr, ...) @printf(ptr {format}, i64 {wide})"
                    ));
                }
                if *newline {
                    if self.globals.freestanding {
                        let lf = self.globals.text("\n");
                        self.line(format!("call void @vita_platform_write(ptr {lf}, i64 1)"));
                    } else {
                        self.line("call i32 @putchar(i32 10)");
                    }
                }
            }
            Statement::Block(block) => self.block(block),
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                let flag = self.expression(condition)?;
                let then_label = self.fresh_label();
                let else_label = self.fresh_label();
                let merge_label = self.fresh_label();
                self.conditional(&flag, &then_label, &else_label);
                self.label(&then_label);
                let outer = self.dominated_bound;
                self.dominated_bound = self.bound_in_arm(condition, true, then_block, None);
                self.block(then_block);
                self.dominated_bound = outer;
                let then_returns = self.terminated;
                if !then_returns {
                    self.branch(&merge_label);
                }
                self.label(&else_label);
                let outer = self.dominated_bound;
                self.dominated_bound = self.bound_in_arm(condition, false, else_block, None);
                self.block(else_block);
                self.dominated_bound = outer;
                let else_returns = self.terminated;
                if !else_returns {
                    self.branch(&merge_label);
                }
                if then_returns && else_returns {
                    self.terminated = true;
                } else {
                    self.label(&merge_label);
                }
            }
            Statement::For {
                index,
                start,
                end,
                body,
                span,
            } => {
                let start = self.expression(start)?;
                let end = self.expression(end)?;
                self.line(format!("store i64 {start}, ptr %slot.{index}"));
                let joined = parallel_region::emit_for(self, *index, &start, &end, body);
                let header = self.fresh_label();
                let body_label = self.fresh_label();
                let step = self.fresh_label();
                let exit = self.fresh_label();
                self.branch(&header);
                self.label(&header);
                let current = self.value(format!("load i64, ptr %slot.{index}"));
                let condition = self.value(format!("icmp ult i64 {current}, {end}"));
                self.conditional(&condition, &body_label, &exit);
                self.label(&body_label);
                self.loops
                    .push((step.clone(), exit.clone(), self.cell_scopes.len()));
                self.block(body);
                self.loops.pop();
                if !self.terminated {
                    self.branch(&step);
                }
                self.label(&step);
                {
                    let current = self.value(format!("load i64, ptr %slot.{index}"));
                    let next = self.arithmetic(Binary::Add, &current, "1", Scalar::Usize, *span);
                    self.line(format!("store i64 {next}, ptr %slot.{index}"));
                    self.branch(&header);
                }
                self.label(&exit);
                if let Some(joined) = joined {
                    self.branch(&joined);
                    self.label(&joined);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                let optimized_exit = auto_parallel::emit(self, condition, body)
                    .or_else(|| parallel_region::emit_while(self, condition, body))
                    .or_else(|| dense_count::emit(self, condition, body))
                    .or_else(|| dense_stride::emit(self, condition, body))
                    .or_else(|| leaf_scan::emit(self, condition, body));
                let header = self.fresh_label();
                let body_label = self.fresh_label();
                let exit = self.fresh_label();
                self.branch(&header);
                self.label(&header);
                let condition = self.expression(condition)?;
                self.conditional(&condition, &body_label, &exit);
                self.label(&body_label);
                self.loops
                    .push((header.clone(), exit.clone(), self.cell_scopes.len()));
                self.block(body);
                self.loops.pop();
                if !self.terminated {
                    self.branch(&header);
                }
                self.label(&exit);
                if let Some(joined) = optimized_exit {
                    self.branch(&joined);
                    self.label(&joined);
                }
            }
            Statement::Loop { body, breaks, .. } => {
                let header = self.fresh_label();
                let exit = self.fresh_label();
                self.branch(&header);
                self.label(&header);
                self.loops
                    .push((header.clone(), exit.clone(), self.cell_scopes.len()));
                self.block(body);
                self.loops.pop();
                if !self.terminated {
                    self.branch(&header);
                }
                if *breaks {
                    self.label(&exit);
                }
            }
            Statement::Break => {
                let (_, exit, depth) = self.loops.last().unwrap().clone();
                self.release_loop_cells(depth);
                self.branch(&exit);
            }
            Statement::Continue => {
                let (next, _, depth) = self.loops.last().unwrap().clone();
                self.release_loop_cells(depth);
                self.branch(&next);
            }
        }
        Some(())
    }

    fn float_convert(&mut self, value: &str, source: Scalar, target: Scalar) -> String {
        if source == target {
            return value.to_owned();
        }
        if source.integer() {
            let bits = source.bits();
            if target.narrow_float() {
                self.globals.integer_narrow_float = true;
                let extension = if source.signed() { "sext" } else { "zext" };
                let wide = if bits == 128 {
                    value.to_owned()
                } else {
                    self.value(format!("{extension} i{bits} {value} to i128"))
                };
                let (magnitude, negative) = if source.signed() {
                    let negative = self.value(format!("icmp slt i128 {wide}, 0"));
                    let flipped = self.value(format!("sub i128 0, {wide}"));
                    let magnitude =
                        self.value(format!("select i1 {negative}, i128 {flipped}, i128 {wide}"));
                    (magnitude, negative)
                } else {
                    (wide, "false".to_owned())
                };
                let (fraction, bias) = if target == Scalar::BFloat16 {
                    (7, 127)
                } else {
                    (10, 15)
                };
                return self.value(format!(
                    "call i16 @__vita_integer_to_narrow(i128 {magnitude}, i1 {negative}, i128 {fraction}, i128 {bias})"
                ));
            }
            let format = scalars::scalar_float_type(target);
            let instruction = if source.signed() { "sitofp" } else { "uitofp" };
            let converted = self.value(format!("{instruction} i{bits} {value} to {format}"));
            return self.value(format!(
                "bitcast {format} {converted} to i{}",
                target.bits()
            ));
        }
        // Some LLVM backends cannot legalize f64->bf16 or even
        // comparisons on bf16 without optional target instructions.
        // Widen/narrow through integer IEEE encodings instead.
        if source.narrow_float() {
            let wide = if source == Scalar::BFloat16 {
                // bfloat16 stores exactly the upper 16 binary32 bits.
                let bits = self.value(format!("zext i16 {value} to i32"));
                self.value(format!("shl i32 {bits}, 16"))
            } else {
                self.globals.narrow_float_conversion = true;
                self.value(format!("call i32 @__vita_f16_to_f32(i16 {value})"))
            };
            return self.float_convert(&wide, Scalar::Float(32), target);
        }
        if source == Scalar::Float(32) && target == Scalar::BFloat16 {
            self.globals.narrow_float_conversion = true;
            return self.value(format!("call i16 @__vita_f32_to_bf16(i32 {value})"));
        }
        if target.narrow_float() {
            self.globals.narrow_float_conversion = true;
            let brain = target == Scalar::BFloat16;
            let wide = self.float_convert(value, source, Scalar::Float(64));
            return self.value(format!(
                "call i16 @__vita_f64_to_narrow(i64 {wide}, i1 {brain})"
            ));
        }
        let from = scalars::scalar_float_type(source);
        let to = scalars::scalar_float_type(target);
        let source_bits = source.bits();
        let target_bits = target.bits();
        let input = self.value(format!("bitcast i{source_bits} {value} to {from}"));
        let output = if source_bits < target_bits {
            self.value(format!("fpext {from} {input} to {to}"))
        } else if source_bits > target_bits {
            self.value(format!("fptrunc {from} {input} to {to}"))
        } else {
            let wide = self.value(format!("fpext {from} {input} to double"));
            self.value(format!("fptrunc double {wide} to {to}"))
        };
        self.value(format!("bitcast {to} {output} to i{target_bits}"))
    }

    fn arithmetic(
        &mut self,
        operation: Binary,
        left: &str,
        right: &str,
        scalar: Scalar,
        span: Span,
    ) -> String {
        let bits = scalar.bits();
        if scalar.narrow_float() {
            let wide = Scalar::Float(64);
            let left = self.float_convert(left, scalar, wide);
            let right = self.float_convert(right, scalar, wide);
            let result = self.arithmetic(operation, &left, &right, wide, span);
            return self.float_convert(&result, wide, scalar);
        }
        if scalar.floating() {
            let float = scalars::float_type(bits);
            let left = self.value(format!("bitcast i{bits} {left} to {float}"));
            let right = self.value(format!("bitcast i{bits} {right} to {float}"));
            let instruction = match operation {
                Binary::Add => "fadd",
                Binary::Subtract => "fsub",
                Binary::Multiply => "fmul",
                Binary::Divide => "fdiv",
                _ => unreachable!("checked floating-point operation"),
            };
            let result = self.value(format!("{instruction} {float} {left}, {right}"));
            return self.value(format!("bitcast {float} {result} to i{bits}"));
        }
        match operation {
            Binary::BitOr => return self.value(format!("or i{bits} {left}, {right}")),
            Binary::BitXor => return self.value(format!("xor i{bits} {left}, {right}")),
            Binary::BitAnd => return self.value(format!("and i{bits} {left}, {right}")),
            Binary::ShiftLeft | Binary::ShiftRight => {
                let valid = self.value(format!("icmp ult i{bits} {right}, {bits}"));
                self.guard(&valid, FailureKind::ShiftCount, span);
                let instruction = if operation == Binary::ShiftLeft {
                    "shl"
                } else if scalar.signed() {
                    "ashr"
                } else {
                    "lshr"
                };
                return self.value(format!("{instruction} i{bits} {left}, {right}"));
            }
            _ => {}
        }
        if matches!(operation, Binary::Divide | Binary::Remainder) {
            let nonzero = self.value(format!("icmp ne i{bits} {right}, 0"));
            self.guard(&nonzero, FailureKind::DivisionByZero, span);
            if scalar.signed() {
                let overflow = self.signed_division_overflow(left, right, scalar);
                let valid = self.value(format!("xor i1 {overflow}, true"));
                self.guard(&valid, FailureKind::Overflow, span);
            }
            return self.integer_division(operation, left, right, scalar);
        }
        let (result, overflow) =
            self.integer_arithmetic_with_overflow(operation, left, right, scalar);
        let valid = self.value(format!("xor i1 {overflow}, true"));
        self.guard(&valid, FailureKind::Overflow, span);
        result
    }

    fn signed_division_overflow(&mut self, left: &str, right: &str, scalar: Scalar) -> String {
        let bits = scalar.bits();
        let minimum = self.value(format!("icmp eq i{bits} {left}, {}", scalar.bounds().0));
        let minus_one = self.value(format!("icmp eq i{bits} {right}, -1"));
        self.value(format!("and i1 {minimum}, {minus_one}"))
    }

    fn integer_division(
        &mut self,
        operation: Binary,
        left: &str,
        right: &str,
        scalar: Scalar,
    ) -> String {
        let bits = scalar.bits();
        let prefix = if scalar.signed() { "s" } else { "u" };
        let operation = if operation == Binary::Divide {
            "div"
        } else {
            "rem"
        };
        self.value(format!("{prefix}{operation} i{bits} {left}, {right}"))
    }

    fn integer_arithmetic_with_overflow(
        &mut self,
        operation: Binary,
        left: &str,
        right: &str,
        scalar: Scalar,
    ) -> (String, String) {
        let bits = scalar.bits();
        let operation = match operation {
            Binary::Add => "add",
            Binary::Subtract => "sub",
            Binary::Multiply => "mul",
            _ => unreachable!(),
        };
        let prefix = if scalar.signed() { "s" } else { "u" };
        let pair_type = format!("{{ i{bits}, i1 }}");
        let pair = self.value(format!("call {pair_type} @llvm.{prefix}{operation}.with.overflow.i{bits}(i{bits} {left}, i{bits} {right})"));
        let result = self.value(format!("extractvalue {pair_type} {pair}, 0"));
        let overflow = self.value(format!("extractvalue {pair_type} {pair}, 1"));
        (result, overflow)
    }

    fn call_arguments<'a>(
        &mut self,
        arguments: &'a [Expression],
        args: &mut Vec<String>,
        scalarized: Option<(usize, usize)>,
        // Ordinary calls may transfer a managed input without a second lease.
        // Method arguments still use the receiver-specific call contract.
        ordinary_callee: Option<usize>,
        consumes: impl Fn(usize) -> bool,
    ) -> Option<Vec<(String, &'a Type)>> {
        let mut leases = Vec::new();
        for (ordinal, argument) in arguments.iter().enumerate() {
            if let Some((position, local)) = scalarized
                && position == ordinal
            {
                let layout = aggregate::layout(&self.records[&local]);
                let value = self.value(format!("load {layout}, ptr %slot.{local}"));
                self.release_record_operand(argument);
                args.push(format!("{layout} {value}"));
                continue;
            }
            let value = self.expression(argument)?;
            if is_owned_cell(&argument.ty) {
                let pointer = self.cell_pointer(&value);
                self.track_reference(&pointer, &argument.ty);
                let transfers = ordinary_callee
                    .is_some_and(|callee| self.globals.managed_borrows.transfers(callee, ordinal));
                if !consumes(ordinal) && !transfers {
                    let lease = if let Some(callee) = ordinary_callee
                        && self.globals.native_proofs
                        && is_cell_map(&argument.ty)
                        && self
                            .globals
                            .split_functions
                            .as_ref()
                            .is_some_and(|unit| !unit.contains(&callee))
                        && *self
                            .globals
                            .foreign_borrows
                            .entry((callee, ordinal))
                            .or_insert_with(|| {
                                managed_borrow::predicts_read_only(
                                    &self.program.functions[callee],
                                    ordinal,
                                )
                            }) {
                        let symbol = &self.symbols[callee];
                        self.value(format!("call ptr @__vita_optional_lease(ptr {symbol}_readonly_v1_{ordinal}, ptr {pointer})"))
                    } else {
                        self.line(format!("call void @__vita_cell_retain(ptr {pointer})"));
                        pointer
                    };
                    self.track_reference(&lease, &argument.ty);
                    leases.push((lease, &argument.ty));
                }
            } else {
                self.track_value(&value, &argument.ty);
            }
            args.push(format!("{} {value}", ty(&argument.ty)));
        }
        Some(leases)
    }

    fn storage(&mut self, op: StorageOp, args: &[Expression]) -> Option<String> {
        let depth = self.temporaries.len();
        let mut operands = Vec::with_capacity(args.len());
        for argument in args {
            let value = self.expression(argument)?;
            let pointer = self.cell_pointer(&value);
            self.track_reference(&pointer, &argument.ty);
            operands.push(pointer);
        }
        let first = &operands[0];
        let value = match op {
            StorageOp::Same => self.value(format!("icmp eq ptr {first}, {}", operands[1])),
            StorageOp::Copy | StorageOp::Clone => {
                self.globals.storage = true;
                self.globals.cell_arrays = true;
                let operation = if !is_cell_map(&args[0].ty) {
                    "copy_cell"
                } else if op == StorageOp::Clone {
                    "clone_map"
                } else {
                    "copy_map"
                };
                let pointer =
                    self.value(format!("call ptr @__vita_storage_{operation}(ptr {first})"));
                self.wrap_cell(&pointer)
            }
        };
        self.release_temporaries(depth);
        self.temporaries.truncate(depth);
        Some(value)
    }

    fn release_leases(&mut self, leases: Vec<(String, &Type)>) {
        for (pointer, layout) in leases.into_iter().rev() {
            self.release_reference(&pointer, layout);
        }
    }

    fn block_value(&mut self, block: &Block, value: &Expression) -> Option<String> {
        self.push_cell_scope(block);
        let result = self.block_statements(block, Some(value));
        self.pop_cell_scope();
        result
    }

    fn c_buffer(
        &mut self,
        symbol: &str,
        pointer: &str,
        grant: &str,
        element: Scalar,
        writable: bool,
    ) -> String {
        assert!(
            !self.globals.freestanding,
            "checked C buffers require a hosted target"
        );
        self.globals.cell_arrays = true;
        if !self
            .globals
            .buffer_symbols
            .iter()
            .any(|seen| seen == symbol)
        {
            self.globals.buffer_symbols.push(symbol.into());
        }
        let bits = element.bits();
        let layout = (bits, writable);
        if !self.globals.buffer_layouts.contains(&layout) {
            self.globals.buffer_layouts.push(layout);
        }
        let mode = if writable { "write" } else { "read" };
        self.value(format!(
            "call ptr @__vita_buffer_{mode}_{bits}(ptr @{symbol}, ptr {pointer}, i1 {grant})"
        ))
    }

    fn c_text(&mut self, symbol: &str, input: &str, binary: bool, span: Span) -> String {
        assert!(
            !self.globals.freestanding,
            "checked C text requires a hosted target"
        );
        if !self
            .globals
            .c_text_symbols
            .iter()
            .any(|seen| seen == symbol)
        {
            self.globals.c_text_symbols.push(symbol.into());
        }
        if !host::provides(symbol) {
            let present = self.value(format!("icmp ne ptr @{symbol}, null"));
            let found = self.fresh_label();
            let missing = self.fresh_label();
            self.conditional(&present, &found, &missing);
            self.label(&missing);
            let location = span.location(self.program.source_file(span));
            let message = format!(
                "vita: C text at {location}: {symbol} is unavailable (pass --c-lib <path> with that callback)\n"
            );
            let text = self.globals.text(&message);
            self.line("call i32 @fflush(ptr null)");
            self.line(format!(
                "call i64 @write(i32 2, ptr {text}, i64 {})",
                message.len()
            ));
            self.line("call void @exit(i32 2)");
            self.line("unreachable");
            self.label(&found);
        }
        let (address, length) = self.split_primitive(input);
        let data = self.value(format!("inttoptr i64 {address} to ptr"));
        let length = self.value(format!("and i64 {length}, {}", i64::MAX));
        let slot = self.primitive_slot("i64".into());
        self.line(format!("store i64 -1, ptr {slot}"));
        let output = self.value(format!(
            "call ptr @{symbol}(ptr {data}, i64 {length}, ptr {slot})"
        ));
        let size = self.value(format!("load i64, ptr {slot}"));
        let nonnull = self.value(format!("icmp ne ptr {output}, null"));
        let fits = self.value(format!("icmp ule i64 {size}, {}", i64::MAX - 8));
        let valid = self.value(format!("and i1 {nonnull}, {fits}"));
        self.guard(&valid, FailureKind::InvalidCText, span);
        if binary {
            let taken = self.value(format!("call i1 @__vita_host_take_binary(ptr {output})"));
            self.guard(&taken, FailureKind::InvalidCText, span);
            let address = self.value(format!("ptrtoint ptr {output} to i64"));
            let result = self.value(format!(
                "call i128 @__vita_raw_make_text(i64 {address}, i64 {size})"
            ));
            self.release_text(input);
            return result;
        }
        let utf8 = self.value(format!(
            "call i1 @__vita_valid_utf8(ptr {output}, i64 {size})"
        ));
        self.guard(&utf8, FailureKind::InvalidCText, span);
        let copied = self.value(format!(
            "call i128 @__vita_text_copy(ptr {output}, i64 {size})"
        ));
        if host::provides(symbol) {
            self.line("call void @__vita_host_release()");
        }
        self.release_text(input);
        copied
    }

    // A missing result means the emitted path already ended in a terminator.
    fn managed_aggregate(
        &mut self,
        expression: &Expression,
        elements: &[Expression],
        reuse: Option<usize>,
    ) -> Option<String> {
        self.globals.cell_arrays = true;
        if matches!(expression.kind, ExpressionKind::CellArrayNew(_))
            && self.written_row(&expression.ty, expression.span).is_none()
            && let Some(array) = self.packed_literal_array(elements)
        {
            return Some(array);
        }
        let depth = match &expression.ty {
            Type::CellArray(element, _) => element.dynamic_shape_depth(),
            _ => 0,
        };
        let compact = self.globals.compact_aggregates
            && matches!(expression.kind, ExpressionKind::CellRecordNew(_))
            && (1..=32).contains(&elements.len());
        let enum_header = if compact && matches!(expression.ty, Type::CellEnum { .. }) {
            aggregate::inline_enum_header(&expression.ty, elements)
        } else {
            None
        };
        if let (Some(header), [_, payload]) = (enum_header, elements)
            && let Some(literal) = aggregate::record_constructor(payload)
        {
            return self.coalesced_enum(literal, header);
        }
        let (fields, has_inline_fields) = self.managed_fields(
            elements,
            compact && matches!(expression.ty, Type::CellRecord { .. }),
            enum_header.is_some(),
            depth,
        )?;
        let array = if let Some(local) = reuse {
            self.release_slot(local);
            let previous = self.value(format!(
                "call ptr @__vita_record_take_storage(ptr %record.reusable.{local})"
            ));
            let incoming = self.current_label.clone();
            let empty = self.value(format!("icmp eq ptr {previous}, null"));
            let allocate = self.fresh_label();
            let join = self.fresh_label();
            self.conditional(&empty, &allocate, &join);
            self.label(&allocate);
            let fresh = self.new_compact_map(elements.len());
            self.branch(&join);
            self.label(&join);
            self.value(format!(
                "phi ptr [ {previous}, %{incoming} ], [ {fresh}, %{allocate} ]"
            ))
        } else if elements.is_empty()
            && let Type::CellArray(element, _) = &expression.ty
            && matches!(element.as_ref(), Type::CellArray(..))
        {
            self.empty_array(element)
        } else if compact {
            self.new_compact_map(elements.len())
        } else if !elements.is_empty()
            && self.written_row(&expression.ty, expression.span) == Some(row_layout::Leaves::Long)
        {
            self.value(format!(
                "call ptr @__vita_row_new(i64 {}, i1 false)",
                elements.len()
            ))
        } else {
            self.value(format!(
                "call ptr @__vita_array_new(i64 {})",
                elements.len()
            ))
        };
        self.initialize_aggregate(&array, fields, compact);
        if has_inline_fields {
            self.mark_inline_record_fields(&array);
        }
        if let Some(header) = enum_header {
            self.set_enum_header(&array, header);
        }
        Some(self.wrap_cell(&array))
    }

    fn coalesced_enum(&mut self, record: &Expression, header: u64) -> Option<String> {
        let ExpressionKind::CellRecordNew(elements) = &record.kind else {
            unreachable!("verified fresh record constructor");
        };
        self.globals.cell_arrays = true;
        let (fields, has_inline_fields) = self.managed_fields(elements, true, false, 0)?;
        self.globals.emits_compact_maps = true;
        self.globals.emits_coalesced_enum_payloads = true;
        let variant = self.value(format!(
            "call ptr @__vita_enum_record_new(i64 {})",
            elements.len()
        ));
        let payload = self.value(format!(
            "call ptr @__vita_enum_record_payload(ptr {variant})"
        ));
        self.initialize_aggregate(&payload, fields, true);
        if has_inline_fields {
            self.mark_inline_record_fields(&payload);
        }
        self.initialize_aggregate(
            &variant,
            vec![("null".into(), false), (payload, true)],
            true,
        );
        self.set_enum_header(&variant, header);
        Some(self.wrap_cell(&variant))
    }

    fn managed_fields(
        &mut self,
        elements: &[Expression],
        inline_scalars: bool,
        inline_tag: bool,
        depth: usize,
    ) -> Option<(Vec<(String, bool)>, bool)> {
        let mut first: Option<String> = None;
        // Own each field individually until every field has been
        // evaluated. A return can then release the initialized subset.
        let mut fields = Vec::with_capacity(elements.len());
        let mut has_inline_fields = false;
        for (index, element) in elements.iter().enumerate() {
            if index == 0 && inline_tag {
                fields.push(("null".into(), false));
                continue;
            }
            if inline_scalars
                && let ExpressionKind::CellNew(payload) = &element.kind
                && let Some(scalar) = payload.ty.scalar()
                && aggregate::can_inline_field(scalar)
            {
                let result = self.expression(payload)?;
                let (pointer, allocated) = self.encode_record_field(&result, scalar.bits());
                if let Some(allocated) = allocated {
                    self.track_reference(&allocated, &element.ty);
                }
                fields.push((pointer, false));
                has_inline_fields = true;
                continue;
            }
            let result = self.expression(element)?;
            let pointer = self.cell_pointer(&result);
            self.track_reference(&pointer, &element.ty);
            if depth != 0 {
                if let Some(first) = &first {
                    self.check_array_shape(first, &pointer, depth, element.span);
                } else {
                    first = Some(pointer.clone());
                }
            }
            fields.push((pointer, is_cell_map(&element.ty)));
        }
        Some((fields, has_inline_fields))
    }

    fn initialize_aggregate(&mut self, map: &str, fields: Vec<(String, bool)>, compact: bool) {
        let slot_function = if compact {
            "__vita_aggregate_initial_slot"
        } else {
            "__vita_array_at"
        };
        for (index, (pointer, tag)) in fields.into_iter().enumerate() {
            let slot = self.value(format!("call ptr @{slot_function}(ptr {map}, i64 {index})"));
            let tagged = self.wrap_cell(&pointer);
            let entry = self.value(format!("insertvalue {{ ptr, i1 }} {tagged}, i1 {tag}, 1"));
            self.line(format!("store {{ ptr, i1 }} {entry}, ptr {slot}"));
        }
    }

    fn set_enum_header(&mut self, map: &str, header: u64) {
        self.globals.emits_inline_enum_headers = true;
        self.line(format!(
            "call void @__vita_map_set_header(ptr {map}, i64 {header})"
        ));
    }

    fn expression(&mut self, expression: &Expression) -> Option<String> {
        // A different planet can return a temporary cell to a caller with no cell locals.
        self.globals.cells |= matches!(expression.ty, Type::Cell(_));
        self.globals.cell_arrays |= is_cell_map(&expression.ty);
        let depth = self.temporaries.len();
        let result = self.expression_inner(expression);
        self.temporaries.truncate(depth);
        result
    }

    fn expression_inner(&mut self, expression: &Expression) -> Option<String> {
        let result = match &expression.kind {
            ExpressionKind::Storage { op, args } => self.storage(*op, args)?,
            ExpressionKind::Primitive { op, args } => self.primitive(*op, args, expression)?,
            ExpressionKind::Integer(value) => value.to_string(),
            ExpressionKind::Text(value) => self.text_literal(value),
            ExpressionKind::CTextCall { symbol, value } => {
                let input = self.expression(value)?;
                self.c_text(
                    symbol,
                    &input,
                    expression.ty == Type::Scalar(Scalar::Octets),
                    expression.span,
                )
            }
            ExpressionKind::Time { op, args } => self.time(*op, args, expression.span)?,
            ExpressionKind::Sync { args } => self.sync(args)?,
            ExpressionKind::ThreadCount => {
                assert!(
                    !self.globals.freestanding,
                    "processor count requires the hosted ABI"
                );
                self.globals.thread_count = true;
                self.value("call i64 @sysconf(i32 84)")
            }
            ExpressionKind::ReadInput { line } => {
                self.globals.read_input = true;
                self.globals.cell_arrays = true;
                let reader = if *line {
                    "__vita_read_line"
                } else {
                    "__vita_read_character"
                };
                let map = self.value(format!("call ptr @{reader}()"));
                self.wrap_cell(&map)
            }
            ExpressionKind::Boolean(value) => value.to_string(),
            ExpressionKind::Unit => String::new(),
            ExpressionKind::Local(local) => {
                if is_owned_cell(&expression.ty) {
                    self.load_owned_cell(*local)
                } else {
                    let value =
                        self.value(format!("load {}, ptr %slot.{local}", ty(&expression.ty)));
                    if is_managed_bytes(&expression.ty) {
                        self.retain_text(&value);
                    }
                    value
                }
            }
            ExpressionKind::ReleaseCells { value, locals } => {
                if self.globals.native_proofs
                    && let Some((slot, owned)) =
                        self.take_last_local(value, |slot| locals.contains(&slot))
                {
                    self.release_cells(locals.iter().filter(|&&other| other != slot));
                    return Some(owned);
                }
                let result = self.expression(value)?;
                self.release_cells(locals);
                result
            }
            ExpressionKind::CellNew(payload) => {
                self.globals.cells = true;
                let value = self.expression(payload)?;
                let data = self.widen_cell_data(value, payload.ty.scalar().unwrap().bits());
                let text = is_managed_bytes(&payload.ty);
                let cell = self.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 {text})"));
                self.value(format!(
                    "insertvalue {{ ptr, i1 }} zeroinitializer, ptr {cell}, 0"
                ))
            }
            ExpressionKind::CellRead(cell) => {
                if self.sparse_copy.is_some()
                    && let Some(value) =
                        sparse_copy::read(self, cell, expression.ty.scalar().unwrap())
                {
                    return Some(value);
                }
                if !self.scan_leaves.is_empty()
                    && let Some(value) = self.scan_load(cell, expression.ty.scalar().unwrap())
                {
                    return Some(value);
                }
                if let Some(value) = self.read_record_field(cell) {
                    return Some(value);
                }
                if let Some(value) = self.read_dense_array(cell)? {
                    return Some(value);
                }
                if self.worker.is_some() {
                    return parallel_region::borrowed_read(self, cell);
                }
                if self.globals.compact_aggregates
                    && !is_managed_bytes(&expression.ty)
                    && let Some(value) =
                        self.read_heap_record_scalar(cell, expression.ty.scalar().unwrap())?
                {
                    return Some(value);
                }
                if let Some(value) = self.reused_path_read(cell, expression.ty.scalar().unwrap()) {
                    return Some(value);
                }
                if self.globals.native_proofs
                    && let Some(value) = self.borrowed_load(cell, &expression.ty)
                {
                    return Some(value);
                }
                if let Some(width) = expression
                    .ty
                    .scalar()
                    .and_then(|scalar| self.packed_read_width(scalar))
                    && let Some(value) = self.read_packed_array(cell, width)?
                {
                    return Some(value);
                }
                let reference = self.expression(cell)?;
                let pointer = self.cell_pointer(&reference);
                let result = self.read_cell_data(&pointer, expression.ty.scalar().unwrap().bits());
                if is_managed_bytes(&expression.ty) {
                    self.retain_text(&result);
                }
                self.release_reference(&pointer, &cell.ty);
                result
            }
            ExpressionKind::CellArrayNew(elements) | ExpressionKind::CellRecordNew(elements) => {
                self.managed_aggregate(expression, elements, None)?
            }
            ExpressionKind::CellRecordField { receiver, field } => {
                let value = self.expression(receiver)?;
                let pointer = self.cell_pointer(&value);
                let result = self.consume_record_field(&pointer, *field);
                self.wrap_cell(&result)
            }
            ExpressionKind::CheckArrayLength {
                array,
                axis,
                length,
            } => {
                let value = self.expression(array)?;
                let pointer = self.cell_pointer(&value);
                let length = self.expression(length)?;
                let valid = self.value(format!(
                    "call i1 @__vita_array_axis_length(ptr {pointer}, i64 {axis}, i64 {length})"
                ));
                self.guard(&valid, FailureKind::ArrayLength, expression.span);
                value
            }
            ExpressionKind::UnwrapResult(result) => {
                let aggregate = self.expression(result)?;
                let map = self.cell_pointer(&aggregate);
                let tag = self.enum_tag(&map);
                let ok = self.value(format!("icmp eq i64 {tag}, 0"));
                self.guard(&ok, FailureKind::UnwrapErr, expression.span);
                let payload = self.consume_record_field(&map, 1);
                self.wrap_cell(&payload)
            }
            ExpressionKind::CellArrayLength(array) => {
                if let ExpressionKind::Local(slot) = array.kind {
                    if let Some(dense) = self.dense_arrays.get(&slot) {
                        return Some(dense.values.len().to_string());
                    }
                    if self.globals.native_proofs {
                        let handle = self.value(format!("load {{ptr,i1}}, ptr %slot.{slot}"));
                        let map = self.cell_pointer(&handle);
                        return Some(self.value(format!("call i64 @__vita_map_header(ptr {map})")));
                    }
                }
                let value = self.expression(array)?;
                let pointer = self.cell_pointer(&value);
                let length = self.value(format!("call i64 @__vita_map_header(ptr {pointer})"));
                self.release_reference(&pointer, &array.ty);
                length
            }
            ExpressionKind::CellArrayIndex { array, index } => {
                let value = self.expression(array)?;
                let pointer = self.cell_pointer(&value);
                self.track_reference(&pointer, &array.ty);
                let index_value = self.expression(index)?;
                let slot = if matches!(array.kind, ExpressionKind::Local(slot) if self.index_is_guarded(slot, index))
                {
                    self.value(format!(
                        "call ptr @__vita_index_at(ptr {pointer}, i64 {index_value})"
                    ))
                } else {
                    self.checked_array_at(&pointer, &index_value, index.span)
                };
                let result = self.value(format!("load ptr, ptr {slot}"));
                self.line(format!("call void @__vita_cell_retain(ptr {result})"));
                self.release_reference(&pointer, &array.ty);
                self.wrap_cell(&result)
            }
            ExpressionKind::CellArraySlice {
                array,
                start,
                end,
                inclusive,
            } => {
                let value = self.expression(array)?;
                let pointer = self.cell_pointer(&value);
                self.track_reference(&pointer, &array.ty);
                let start = self.expression(start)?;
                let end = self.expression(end)?;
                let length = self.value(format!("call i64 @__vita_map_header(ptr {pointer})"));
                let valid_start = self.value(format!("icmp ule i64 {start}, {end}"));
                let predicate = if *inclusive { "ult" } else { "ule" };
                let valid_end = self.value(format!("icmp {predicate} i64 {end}, {length}"));
                let valid = self.value(format!("and i1 {valid_start}, {valid_end}"));
                self.guard(&valid, FailureKind::Bounds, expression.span);
                let end = if *inclusive {
                    self.value(format!("add nuw i64 {end}, 1"))
                } else {
                    end
                };
                let rank = expression.ty.array_dimensions().skip(1).count();
                let result = self.value(format!(
                    "call ptr @__vita_array_slice(ptr {pointer}, i64 {start}, i64 {end}, i64 {rank})"
                ));
                self.release_reference(&pointer, &array.ty);
                self.wrap_cell(&result)
            }
            ExpressionKind::CellAccess { cell, shared } => {
                let cell = self.expression(cell)?;
                self.value(format!("insertvalue {{ ptr, i1 }} {cell}, i1 {shared}, 1"))
            }
            ExpressionKind::CellGrant(cell) => {
                let value = self.expression(cell)?;
                let (pointer, grant) = self.cell_pointer_and_grant(&value);
                self.release_reference(&pointer, &cell.ty);
                grant
            }
            ExpressionKind::BlockValue { block, value } => self.block_value(block, value)?,
            ExpressionKind::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                let flag = self.expression(condition)?;
                let then_label = self.fresh_label();
                let else_label = self.fresh_label();
                let merge = self.fresh_label();
                self.conditional(&flag, &then_label, &else_label);

                let mut arms = Vec::new();
                for (label, block, value) in [
                    (&then_label, then_block, then_value),
                    (&else_label, else_block, else_value),
                ] {
                    self.label(label);
                    let outer = self.dominated_bound;
                    self.dominated_bound =
                        self.bound_in_arm(condition, label == &then_label, block, Some(value));
                    let result = self.block_value(block, value);
                    self.dominated_bound = outer;
                    if let Some(result) = result {
                        arms.push(format!("[ {result}, %{} ]", self.current_label));
                        self.branch(&merge);
                    }
                }
                if arms.is_empty() {
                    return None;
                }
                self.label(&merge);
                if expression.ty == Type::Unit {
                    String::new()
                } else {
                    self.value(format!("phi {} {}", ty(&expression.ty), arms.join(", ")))
                }
            }
            ExpressionKind::Move(local) => {
                self.line(format!("store i1 false, ptr %flag.{local}"));
                self.value(format!("load {}, ptr %slot.{local}", ty(&expression.ty)))
            }
            ExpressionKind::IncrementProven(local) => {
                let value = self.value(format!("load i64, ptr %slot.{local}"));
                self.value(format!("add nuw i64 {value}, 1"))
            }
            ExpressionKind::Array(elements) | ExpressionKind::Construct(elements) => {
                let mut aggregate = "zeroinitializer".to_string();
                for (index, element) in elements.iter().enumerate() {
                    let value = self.expression(element)?;
                    aggregate = self.value(format!(
                        "insertvalue {} {aggregate}, {} {value}, {index}",
                        ty(&expression.ty),
                        ty(&element.ty)
                    ));
                }
                aggregate
            }
            ExpressionKind::Field { base, field } => {
                let aggregate = self.expression(base)?;
                self.value(format!(
                    "extractvalue {} {aggregate}, {field}",
                    ty(&base.ty)
                ))
            }
            ExpressionKind::Variant { variant, values } => {
                let layout = ty(&expression.ty);
                let (slots, offsets) = expression.ty.enum_layout();
                let mut aggregate = self.value(format!(
                    "insertvalue {layout} zeroinitializer, i32 {variant}, 0"
                ));
                for (position, value) in values.iter().enumerate() {
                    let result = self.expression(value)?;
                    let slot = offsets[*variant] + position;
                    aggregate = self.value(format!(
                        "insertvalue {layout} {aggregate}, i{} {result}, {}",
                        slots[slot].bits(),
                        slot + 1
                    ));
                }
                aggregate
            }
            ExpressionKind::Try(value, cleanups) => {
                let aggregate = self.expression(value)?;
                let layout = ty(&value.ty);
                let tag = self.value(format!("extractvalue {layout} {aggregate}, 0"));
                let is_ok = self.value(format!("icmp eq i32 {tag}, 0"));
                let ok = self.fresh_label();
                let error = self.fresh_label();
                self.conditional(&is_ok, &ok, &error);
                self.label(&error);
                let (source_slots, source_offsets) = value.ty.enum_layout();
                let result_type = &self.function.result;
                let result_layout = ty(result_type);
                let (target_slots, target_offsets) = result_type.enum_layout();
                let mut converted = self.value(format!(
                    "insertvalue {result_layout} zeroinitializer, i32 1, 0"
                ));
                for position in 0..source_slots.len() - source_offsets[1] {
                    let from = source_offsets[1] + position;
                    let to = target_offsets[1] + position;
                    let field =
                        self.value(format!("extractvalue {layout} {aggregate}, {}", from + 1));
                    converted = self.value(format!(
                        "insertvalue {result_layout} {converted}, i{} {field}, {}",
                        target_slots[to].bits(),
                        to + 1
                    ));
                }
                for &local in cleanups {
                    self.drop(local);
                }
                self.return_value(&converted);
                self.label(&ok);
                if expression.ty == Type::Unit {
                    String::new()
                } else {
                    self.value(format!("extractvalue {layout} {aggregate}, 1"))
                }
            }
            ExpressionKind::SharedSlice(local) | ExpressionKind::MutableSlice(local) => {
                let Type::Array(_, length) = self.function.locals[*local].ty else {
                    unreachable!()
                };
                let pointer = self.value(format!(
                    "getelementptr {}, ptr %slot.{local}, i64 0, i64 0",
                    ty(&self.function.locals[*local].ty)
                ));
                let aggregate = self.value(format!(
                    "insertvalue {{ ptr, i64 }} zeroinitializer, ptr {pointer}, 0"
                ));
                self.value(format!(
                    "insertvalue {{ ptr, i64 }} {aggregate}, i64 {length}, 1"
                ))
            }
            ExpressionKind::Length(slice) => {
                let slice = self.expression(slice)?;
                self.value(format!("extractvalue {{ ptr, i64 }} {slice}, 1"))
            }
            ExpressionKind::IndexChecked { slice, index } => {
                let slice = self.expression(slice)?;
                let index = self.expression(index)?;
                let length = self.value(format!("extractvalue {{ ptr, i64 }} {slice}, 1"));
                let valid = self.value(format!("icmp ult i64 {index}, {length}"));
                self.guard(&valid, FailureKind::Bounds, expression.span);
                let pointer = self.value(format!("extractvalue {{ ptr, i64 }} {slice}, 0"));
                let address = self.value(format!(
                    "getelementptr {}, ptr {pointer}, i64 {index}",
                    ty(&expression.ty)
                ));
                self.value(format!("load {}, ptr {address}", ty(&expression.ty)))
            }
            ExpressionKind::IndexProven { slice, index } => {
                let slice = self.expression(slice)?;
                let index = self.expression(index)?;
                let pointer = self.value(format!("extractvalue {{ ptr, i64 }} {slice}, 0"));
                let address = self.value(format!(
                    "getelementptr inbounds {}, ptr {pointer}, i64 {index}",
                    ty(&expression.ty)
                ));
                self.value(format!("load {}, ptr {address}", ty(&expression.ty)))
            }
            ExpressionKind::CheckedNegate(value) => {
                let value = self.expression(value)?;
                let scalar = expression.ty.scalar().unwrap();
                if scalar.floating() {
                    let bits = scalar.bits();
                    let sign = 1u128 << (bits - 1);
                    return Some(self.value(format!("xor i{bits} {value}, {sign}")));
                }
                self.arithmetic(
                    Binary::Subtract,
                    "0",
                    &value,
                    expression.ty.scalar().unwrap(),
                    expression.span,
                )
            }
            ExpressionKind::Not(value) => {
                let value = self.expression(value)?;
                self.value(format!("xor i1 {value}, true"))
            }
            ExpressionKind::BinaryProven {
                operation,
                left,
                right,
            } => {
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                let scalar = expression.ty.scalar().unwrap();
                let instruction = match operation {
                    Binary::Add => "add",
                    Binary::Subtract => "sub",
                    Binary::Multiply => "mul",
                    _ => unreachable!("verified integer arithmetic"),
                };
                let flag = if scalar.signed() { "nsw" } else { "nuw" };
                let bits = scalar.bits();
                self.value(format!("{instruction} {flag} i{bits} {left}, {right}"))
            }
            ExpressionKind::CheckedBinary {
                operation,
                left,
                right,
            } => {
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                self.arithmetic(
                    *operation,
                    &left,
                    &right,
                    expression.ty.scalar().unwrap(),
                    expression.span,
                )
            }
            ExpressionKind::Compare {
                operation,
                left,
                right,
            } => {
                let scalar = left.ty.scalar().unwrap();
                assert!(scalar != Scalar::Octets, "checked comparison operand");
                if scalar == Scalar::Str {
                    let depth = self.temporaries.len();
                    let left_value = self.text_consumer_operand(left)?;
                    let right_value = self.text_consumer_operand(right)?;
                    self.globals.text_scalar = true;
                    let equals = self.value(format!(
                        "call i1 @__vita_str_eq(i128 {left_value}, i128 {right_value})"
                    ));
                    self.release_temporaries(depth);
                    self.temporaries.truncate(depth);
                    return Some(if *operation == Binary::NotEqual {
                        self.value(format!("xor i1 {equals}, true"))
                    } else {
                        equals
                    });
                }
                let left_value = self.expression(left)?;
                let right_value = self.expression(right)?;
                if scalar.floating() {
                    let comparison = if scalar.narrow_float() {
                        Scalar::Float(32)
                    } else {
                        scalar
                    };
                    let bits = comparison.bits();
                    let float = scalars::scalar_float_type(comparison);
                    let left_value = self.float_convert(&left_value, scalar, comparison);
                    let right_value = self.float_convert(&right_value, scalar, comparison);
                    let left = self.value(format!("bitcast i{bits} {left_value} to {float}"));
                    let right = self.value(format!("bitcast i{bits} {right_value} to {float}"));
                    let predicate = match operation {
                        Binary::Equal => "oeq",
                        Binary::NotEqual => "une",
                        Binary::Less => "olt",
                        Binary::LessEqual => "ole",
                        Binary::Greater => "ogt",
                        Binary::GreaterEqual => "oge",
                        _ => unreachable!("checked floating-point comparison"),
                    };
                    return Some(self.value(format!("fcmp {predicate} {float} {left}, {right}")));
                }
                let signed = scalar.signed();
                let predicate = match (operation, signed) {
                    (Binary::Equal, _) => "eq",
                    (Binary::NotEqual, _) => "ne",
                    (Binary::Less, true) => "slt",
                    (Binary::Less, false) => "ult",
                    (Binary::LessEqual, true) => "sle",
                    (Binary::LessEqual, false) => "ule",
                    (Binary::Greater, true) => "sgt",
                    (Binary::Greater, false) => "ugt",
                    (Binary::GreaterEqual, true) => "sge",
                    (Binary::GreaterEqual, false) => "uge",
                    _ => unreachable!(),
                };
                self.value(format!(
                    "icmp {predicate} {} {left_value}, {right_value}",
                    ty(&left.ty)
                ))
            }
            ExpressionKind::Logical {
                operation,
                left,
                right,
            } => {
                let left = self.expression(left)?;
                let predecessor = self.current_label.clone();
                let right_label = self.fresh_label();
                let merge_label = self.fresh_label();
                let shortcut = if *operation == Binary::And {
                    self.conditional(&left, &right_label, &merge_label);
                    "false"
                } else {
                    self.conditional(&left, &merge_label, &right_label);
                    "true"
                };
                self.label(&right_label);
                if let Some(right) = self.expression(right) {
                    let right_predecessor = self.current_label.clone();
                    self.branch(&merge_label);
                    self.label(&merge_label);
                    self.value(format!(
                        "phi i1 [ {shortcut}, %{predecessor} ], [ {right}, %{right_predecessor} ]"
                    ))
                } else {
                    self.label(&merge_label);
                    shortcut.to_owned()
                }
            }
            ExpressionKind::CellMethodCall {
                callee,
                receiver,
                arguments,
                shared,
            } => {
                let (original, grant, target) = match receiver {
                    CellReceiver::Place { local, path } => {
                        let root = self.load_owned_cell(*local);
                        let root = self.cell_pointer_and_grant(&root);
                        if path.is_empty() {
                            (root.0.clone(), root.1.clone(), Some((*local, root.0, None)))
                        } else {
                            self.track_map(&root.0);
                            let (selected, projected) =
                                self.project_path(&root.0, path.iter().map(path_projection))?;
                            (selected, root.1, Some((*local, root.0, Some(projected))))
                        }
                    }
                    CellReceiver::Value(value) => {
                        let value = self.expression(value)?;
                        let (pointer, grant) = self.cell_pointer_and_grant(&value);
                        (pointer, grant, None)
                    }
                };
                self.track_map(&original);
                self.line(format!("call void @__vita_cell_retain(ptr {original})"));
                self.track_map(&original);
                let permission = if *shared { "true" } else { &grant };
                let mut snapshot = original.clone();
                let (result, changed, leases) = match callee {
                    ReceiverCallee::Function(function) => {
                        let method = &self.program.functions[*function];
                        let argument = self.wrap_cell(&original);
                        let argument = self.value(format!(
                            "insertvalue {{ ptr, i1 }} {argument}, i1 {permission}, 1"
                        ));
                        let mut args = vec![format!("{{ ptr, i1 }} {argument}")];
                        let leases =
                            self.call_arguments(arguments, &mut args, None, None, |ordinal| {
                                method.consumes_octet_parameter(ordinal + 1)
                            })?;
                        if method.transfers_buffer_receiver()
                            && let Some((local, _, None)) = &target
                        {
                            // Capture precedes argument evaluation. Transfer the local's
                            // reference only if it still denotes the captured binding.
                            let current = self.load_cell_handle(*local);
                            let (pointer, current_grant) = self.cell_pointer_and_grant(&current);
                            let same = self.value(format!("icmp eq ptr {pointer}, {original}"));
                            let same_grant =
                                self.value(format!("icmp eq i1 {current_grant}, {grant}"));
                            let transfer = self.value(format!("and i1 {same}, {same_grant}"));
                            let take = self.fresh_label();
                            let ready = self.fresh_label();
                            self.conditional(&transfer, &take, &ready);
                            self.label(&take);
                            self.release_slot(*local);
                            self.line(format!("call void @__vita_array_release(ptr {original})"));
                            self.branch(&ready);
                            self.label(&ready);
                            snapshot = self
                                .value(format!("select i1 {transfer}, ptr null, ptr {original}"));
                        }
                        let layout = abi_result(method);
                        let symbol = self.function_reference(*function);
                        let pair =
                            self.value(format!("call {layout} {symbol}({})", args.join(", ")));
                        let (result, returned) = if expression.ty == Type::Unit {
                            (String::new(), pair)
                        } else {
                            let result = self.value(format!("extractvalue {layout} {pair}, 0"));
                            let returned = self.value(format!("extractvalue {layout} {pair}, 1"));
                            (result, returned)
                        };
                        (result, self.cell_pointer(&returned), leases)
                    }
                    ReceiverCallee::Staged { binding, body } => {
                        self.store_cell_with_grant(*binding, &original, permission);
                        // Transfer the second retain into the local's cleanup scope.
                        self.forget_map(&original);
                        self.cell_scopes.push(vec![*binding]);
                        let result = self.expression(body);
                        let updated = result.as_ref().map(|_| {
                            let receiver = self.load_owned_cell(*binding);
                            self.cell_pointer(&receiver)
                        });
                        self.pop_cell_scope();
                        (result?, updated.expect("staged receiver"), Vec::new())
                    }
                    ReceiverCallee::CBuffer {
                        symbol,
                        element,
                        writable,
                    } => {
                        let changed =
                            self.c_buffer(symbol, &original, permission, *element, *writable);
                        (String::new(), changed, Vec::new())
                    }
                };
                if let Some((local, root, projected)) = target {
                    let root_type = &self.function.locals[local].ty;
                    let different = self.value(format!("icmp ne ptr {snapshot}, {changed}"));
                    let writeback = self.fresh_label();
                    let forget = self.fresh_label();
                    let done = self.fresh_label();
                    self.conditional(&different, &writeback, &forget);
                    self.label(&writeback);
                    self.release_slot(local);
                    if let Some(projected) = &projected {
                        let updated =
                            self.detach_projected_path(&root, projected, &mut |emitter, child| {
                                emitter
                                    .line(format!("call void @__vita_array_release(ptr {child})"));
                                changed.clone()
                            });
                        self.store_cell_with_grant(local, &updated, &grant);
                    } else {
                        self.store_cell_with_grant(local, &changed, &grant);
                    }
                    self.branch(&done);
                    self.label(&forget);
                    self.line(format!("call void @__vita_array_release(ptr {changed})"));
                    if let Some(projected) = &projected {
                        self.release_path_snapshots(projected);
                        self.release_reference(&root, root_type);
                    }
                    self.branch(&done);
                    self.label(&done);
                } else {
                    self.line(format!("call void @__vita_array_release(ptr {changed})"));
                }
                self.release_leases(leases);
                self.line(format!("call void @__vita_array_release(ptr {snapshot})"));
                result
            }
            ExpressionKind::Parallel { function, args } => {
                self.globals.threads = true;
                self.globals.cell_arrays = true;
                let worker = self.function_reference(*function);
                if let [source] = args.as_slice() {
                    let group = self.expression(source)?;
                    let map = self.cell_pointer(&group);
                    let result = self.value(format!(
                        "call ptr @__vita_thread_array(ptr {worker}, ptr {map})"
                    ));
                    self.release_reference(&map, &source.ty);
                    return Some(self.wrap_cell(&result));
                }
                let len = args.len();
                let values = self.primitive_slot(format!("[{len} x i64]"));
                for (i, arg) in args.iter().enumerate() {
                    let value = self.expression(arg)?;
                    let slot = self.value(format!("getelementptr i64, ptr {values}, i64 {i}"));
                    self.line(format!("store i64 {value}, ptr {slot}"));
                }
                let result = self.value(format!(
                    "call ptr @__vita_thread_group(ptr {worker}, ptr {values}, i64 {len})"
                ));
                self.wrap_cell(&result)
            }
            ExpressionKind::Call {
                function,
                arguments,
            } => {
                let mut args = Vec::new();
                let callee = &self.program.functions[*function];
                let scalarized = self
                    .globals
                    .record_borrows
                    .get(function)
                    .and_then(|borrow| {
                        let local = aggregate::local(arguments.get(borrow.ordinal)?)?;
                        self.records
                            .contains_key(&local)
                            .then_some((borrow.ordinal, local))
                    });
                let leases = self.call_arguments(
                    arguments,
                    &mut args,
                    scalarized,
                    Some(*function),
                    |ordinal| callee.consumes_octet_parameter(ordinal),
                )?;
                let layout = ty(&callee.result);
                let (symbol, suffix) = if scalarized.is_some() {
                    self.globals.borrowed_records.insert(*function);
                    (self.symbols[*function].as_str(), "_record")
                } else {
                    (self.function_reference(*function), "")
                };
                let call = format!("call {layout} {symbol}{suffix}({})", args.join(", "));
                let result = if layout == "void" {
                    self.line(call);
                    String::new()
                } else {
                    self.value(call)
                };
                self.release_leases(leases);
                result
            }
        };
        Some(result)
    }
}

fn entry(program: &Program, globals: &mut Globals, symbol: &str, split: bool) -> String {
    let result = &program.functions[program.entry].result;
    if globals.freestanding {
        let ty = ty(result);
        let mut output = format!("define {ty} @vita_main() {{\nentry:\n");
        if *result == Type::Unit {
            writeln!(output, "  call void {symbol}()\n  ret void").unwrap();
        } else {
            writeln!(
                output,
                "  %result = call {ty} {symbol}()\n  ret {ty} %result"
            )
            .unwrap();
        }
        output.push_str("}\n");
        return output;
    }
    let mut output = if split || host::uses_arguments(&globals.c_text_symbols) {
        concat!(
            "define i32 @main(i32 %argc, ptr %argv) {\nentry:\n",
            "  store i32 %argc, ptr @__vita_host_argc\n",
            "  store ptr %argv, ptr @__vita_host_argv\n"
        )
    } else {
        "define i32 @main() {\nentry:\n"
    }
    .to_string();
    match result {
        Type::Unit => {
            writeln!(output, "  call void {symbol}()").unwrap();
        }
        Type::Scalar(Scalar::Bool) => {
            let true_text = globals.text("true");
            let false_text = globals.text("false");
            writeln!(output, "  %result = call i1 {symbol}()\n  %text = select i1 %result, ptr {true_text}, ptr {false_text}\n  %printed = call i32 @puts(ptr %text)").unwrap();
        }
        Type::Scalar(scalar) => {
            let bits = scalar.bits();
            writeln!(output, "  %result = call i{bits} {symbol}()").unwrap();
            if let Some(printer) = globals.scalar_printer(*scalar) {
                writeln!(
                    output,
                    "  call void {printer}(i{bits} %result)\n  call i32 @putchar(i32 10)"
                )
                .unwrap();
                if *scalar == Scalar::Str {
                    globals.text_storage = true;
                    output.push_str("  call void @__vita_text_release(i128 %result)\n");
                }
                output.push_str("  ret i32 0\n}\n");
                return output;
            }
            let value = if bits < 64 {
                let extension = if scalar.signed() { "sext" } else { "zext" };
                writeln!(output, "  %wide = {extension} i{bits} %result to i64").unwrap();
                "%wide"
            } else {
                "%result"
            };
            let format = globals.text(if scalar.signed() { "%lld\n" } else { "%llu\n" });
            writeln!(
                output,
                "  %printed = call i32 (ptr, ...) @printf(ptr {format}, i64 {value})"
            )
            .unwrap();
        }
        _ => unreachable!("checked entry return type"),
    }
    output.push_str("  ret i32 0\n}\n");
    output
}
