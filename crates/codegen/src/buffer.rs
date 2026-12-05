use super::bootstrap::{self, WIDE, WORD};
use std::{fmt::Write, sync::OnceLock};
use vita_core::ir::{Scalar::Bool, Type};

pub(super) fn emit_runtime(output: &mut String, layouts: &[(u32, bool)]) {
    if layouts.is_empty() {
        return;
    }
    output.push_str(include_str!("buffer.ll"));
    output.push_str(include_str!("buffer_scalar.ll"));
    output.push_str(ffi_runtime());
    for &(bits, writable) in layouts {
        let mode = if writable { "write" } else { "read" };
        writeln!(output, r#"
define internal ptr @__vita_buffer_{mode}_{bits}(ptr %foreign, ptr %map, i1 %shared) {{
  %callback = ptrtoint ptr %foreign to i64
  %array = ptrtoint ptr %map to i64
  %address = call i64 @__vita_rt_ffi_call_buffer(i64 %callback, i64 %array, i1 %shared, i64 {}, i1 {writable})
  %result = inttoptr i64 %address to ptr
  ret ptr %result
}}"#, bits / 8).unwrap();
    }
}

fn ffi_runtime() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        bootstrap::lower(
            include_str!("../../../runtime/bootstrap/ffi.vita"),
            "ffi",
            &[
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("array_length", &[WORD], Type::Scalar(WORD)),
                ("packed_read", &[WORD], Type::Scalar(WORD)),
                ("array_value", &[WORD, WORD, WORD], Type::Scalar(WIDE)),
                ("load_element", &[WORD, WORD], Type::Scalar(WIDE)),
                ("store_element", &[WORD, WORD, WIDE], Type::Unit),
                ("invoke", &[WORD, WORD, WORD], Type::Unit),
                ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
                ("commit", &[WORD, Bool, WORD, WIDE], Type::Scalar(WORD)),
                ("allocation_failed", &[], Type::Unit),
            ],
        )
    })
}

pub fn ffi_object_ir() -> String {
    let mut body = include_str!("buffer_interpreter.ll").to_owned();
    body.push_str(include_str!("buffer_scalar.ll"));
    body.push_str(ffi_runtime());
    bootstrap::host_object_ir(&body)
}
