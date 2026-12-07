pub mod modules;
// Runtime code is compiled once by the same by-value Checked IR emitter used
// for application functions. It cannot allocate a Vita cell to implement one.
use super::{Emitter, Globals, encode_text};
use std::fmt::Write;
use vita_core::ir::{Scalar, Type};

mod check;

pub fn lower(source: &str, module: &str, bindings: &[(&str, &[Scalar], Type)]) -> String {
    let (program, strings) = check::compile(source, bindings, &|_, _, _| {})
        .unwrap_or_else(|e| panic!("runtime/bootstrap/{module}.vita: {e}"));
    let mut globals = Globals::default();
    let internal = format!("@__vita_rt_{module}_");
    let symbols: Vec<_> = program
        .functions
        .iter()
        .map(|f| {
            if let Some(index) = f.name.strip_prefix("@cstring") {
                format!("@__vita_literal_{module}_{index}")
            } else if bindings.iter().any(|(name, _, _)| *name == f.name) {
                format!("@__vita_raw_{}", f.name)
            } else {
                format!("{internal}{}", f.name)
            }
        })
        .collect();
    let mut ir = String::new();
    for (index, f) in program.functions.iter().enumerate() {
        if index != program.entry && symbols[index].starts_with(&internal) {
            ir.push_str(&Emitter::new(&program, f, &mut globals, &symbols).function(index, false));
        }
    }
    for (i, text) in strings.iter().enumerate() {
        let size = text.len() + 1;
        writeln!(
            ir,
            "@.vita.cstr.{module}.{i} = private unnamed_addr constant [{size} x i8] c\"{}\"",
            encode_text(text)
        )
        .unwrap();
        writeln!(ir, "define internal i64 @__vita_literal_{module}_{i}() {{\n  %p = ptrtoint ptr @.vita.cstr.{module}.{i} to i64\n  ret i64 %p\n}}").unwrap();
    }
    assert!(!globals.cells && !globals.cell_arrays && !globals.text_storage);
    for (i, text) in globals.texts.iter().enumerate() {
        writeln!(
            ir,
            "@.vita.text.{i} = private unnamed_addr constant [{} x i8] c\"{}\"",
            text.len() + 1,
            encode_text(text)
        )
        .unwrap();
    }
    ir.replace("@.vita.text.", &format!("@.vita.rt.{module}."))
}

pub(super) const WORD: Scalar = Scalar::Usize;
pub(super) const WIDE: Scalar = Scalar::Integer {
    bits: 128,
    signed: true,
};

pub(super) fn memory() -> &'static str {
    use std::sync::OnceLock;
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| crate::bootstrap::modules::MEMORY.lower())
}

pub(super) fn text_storage() -> &'static str {
    static IR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IR.get_or_init(|| crate::bootstrap::modules::TEXT.lower())
}

pub fn stack_object_ir() -> String {
    let body = crate::bootstrap::modules::STACK.lower();
    format!(
        "target triple = \"{}\"\n{}\n{body}",
        crate::TARGET,
        include_str!("stack_abi.ll")
    )
}

pub(super) fn native_stack_guard() -> String {
    // Native modules can already define the generic raw memory bridge.
    format!(
        "{}\n{}\n{}",
        include_str!("stack_abi.ll").replace(
            "define hidden i64 @vita_stack_base",
            "define internal i64 @vita_stack_base"
        ),
        modules::STACK.lower(),
        include_str!("native_stack.ll")
    )
    .replace("@__vita_raw_load_word(", "@__vita_raw_stack_load_word(")
}

/// Hosted interpreter binary128 bridge. The pointer ABI keeps unstable
/// target floating types out of the Rust caller.
pub fn quad_object_ir() -> String {
    let mut ir = include_str!("quad_abi.ll").to_owned();
    ir.push_str(&crate::bootstrap::modules::QUAD.lower());
    for (name, opcode) in [
        ("add", "fadd"),
        ("sub", "fsub"),
        ("mul", "fmul"),
        ("div", "fdiv"),
    ] {
        writeln!(
            ir,
            "define internal i128 @__vita_raw_quad_{name}(i128 %left, i128 %right) {{
              %a = bitcast i128 %left to fp128
              %b = bitcast i128 %right to fp128
              %result = {opcode} fp128 %a, %b
              %bits = bitcast fp128 %result to i128
              ret i128 %bits
            }}"
        )
        .unwrap();
    }
    ir
}

/// Link a runtime fragment into the interpreter with the same raw scalar
/// operations and checked-arithmetic failure path used in compiled programs.
pub fn host_object_ir(fragment: &str) -> String {
    let mut ir = format!("target triple = \"{}\"\n", crate::TARGET);
    ir.push_str(include_str!("bootstrap_host.ll"));
    ir.push_str(include_str!("raw_memory.ll"));
    super::declare_checked_arithmetic(&mut ir);
    ir.push_str(fragment);
    ir
}
