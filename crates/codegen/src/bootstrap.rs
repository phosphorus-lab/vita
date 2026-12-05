// Runtime code is compiled once by the same by-value Checked IR emitter used
// for foundation functions. It cannot allocate a Vita cell to implement one.
use super::{Emitter, Globals, encode_text};
use std::fmt::Write;
use vita_core::ir::{Scalar, Type};

pub fn lower(source: &str, module: &str, bindings: &[(&str, &[Scalar], Type)]) -> String {
    let (program, strings) = vita_foundation::compile_bootstrap(source, bindings)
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
    IR.get_or_init(|| {
        lower(
            include_str!("../../../runtime/bootstrap/memory.vita"),
            "memory",
            &[
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("load_wide", &[WORD], Type::Scalar(WIDE)),
                ("store_wide", &[WORD, WIDE], Type::Unit),
                ("load_flag", &[WORD], Type::Scalar(Scalar::Bool)),
                ("store_flag", &[WORD, Scalar::Bool], Type::Unit),
                ("release_text", &[WIDE], Type::Unit),
            ],
        )
    })
}

pub(super) fn text_storage() -> &'static str {
    static IR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IR.get_or_init(|| {
        lower(
            include_str!("../../../runtime/bootstrap/text.vita"),
            "text",
            &[
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
                ("text_address", &[WIDE], Type::Scalar(WORD)),
                ("make_text", &[WORD, WORD], Type::Scalar(WIDE)),
            ],
        )
    })
}

pub fn stack_object_ir() -> String {
    let int = Scalar::Integer {
        bits: 32,
        signed: true,
    };
    let body = lower(
        include_str!("../../../runtime/bootstrap/stack.vita"),
        "stack",
        &[
            ("current_thread", &[], Type::Scalar(WORD)),
            ("thread_attributes", &[WORD, WORD], Type::Scalar(int)),
            ("attribute_stack", &[WORD, WORD, WORD], Type::Scalar(int)),
            ("destroy_attributes", &[WORD], Type::Unit),
            ("load_word", &[WORD], Type::Scalar(WORD)),
        ],
    );
    format!(
        "target triple = \"{}\"\n{}\n{body}",
        crate::TARGET,
        include_str!("stack_abi.ll")
    )
}

/// Hosted interpreter binary128 bridge. The pointer ABI keeps unstable
/// target floating types out of the Rust caller.
pub fn quad_object_ir() -> String {
    let mut ir = include_str!("quad_abi.ll").to_owned();
    ir.push_str(&lower(
        include_str!("../../../runtime/bootstrap/quad.vita"),
        "quad",
        &[
            ("quad_load_byte", &[WORD], Type::Scalar(WORD)),
            ("quad_load_wide", &[WORD], Type::Scalar(WIDE)),
            ("quad_from_text", &[WORD, WORD], Type::Scalar(WORD)),
            ("quad_add", &[WIDE, WIDE], Type::Scalar(WIDE)),
            ("quad_sub", &[WIDE, WIDE], Type::Scalar(WIDE)),
            ("quad_mul", &[WIDE, WIDE], Type::Scalar(WIDE)),
            ("quad_div", &[WIDE, WIDE], Type::Scalar(WIDE)),
        ],
    ));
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
