use super::bootstrap::{self, WORD};
use std::{fmt::Write, sync::OnceLock};
use vita_core::ir::{Scalar, Type};

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let long = Scalar::Integer {
            bits: 64,
            signed: true,
        };
        let mut body = include_str!("process_abi.ll").to_owned();
        let functions = bootstrap::lower(
            include_str!("../../../runtime/bootstrap/process.vita"),
            "process",
            &[
                ("cmd_byte", &[WORD], Type::Scalar(WORD)),
                ("cmd_put_byte", &[WORD, WORD], Type::Unit),
                ("cmd_c_length", &[WORD], Type::Scalar(WORD)),
                ("cmd_write_stderr", &[WORD, WORD], Type::Scalar(long)),
                ("cmd_os_error", &[], Type::Scalar(long)),
                ("cmd_leave", &[long], Type::Unit),
                ("cmd_error_message", &[long], Type::Scalar(WORD)),
                ("cmd_columns", &[WORD], Type::Scalar(WORD)),
                ("cmd_open_locale", &[WORD], Type::Scalar(WORD)),
                ("cmd_language_codeset", &[WORD], Type::Scalar(WORD)),
                ("cmd_equal", &[WORD, WORD], Type::Scalar(Scalar::Bool)),
                ("cmd_close_locale", &[WORD], Type::Unit),
                ("cmd_environment", &[WORD], Type::Scalar(WORD)),
                ("cmd_poll_read", &[long, long], Type::Scalar(long)),
                ("cmd_read_fd", &[long, WORD, WORD], Type::Scalar(long)),
                ("cmd_close_fd", &[long], Type::Unit),
                ("cmd_word", &[long], Type::Scalar(WORD)),
                ("cmd_flush_output", &[], Type::Scalar(long)),
                ("cmd_make_pipe", &[WORD], Type::Scalar(long)),
                ("cmd_load_int", &[WORD], Type::Scalar(long)),
                ("cmd_actions_init", &[WORD], Type::Scalar(long)),
                ("cmd_actions_dup", &[WORD, long, long], Type::Scalar(long)),
                ("cmd_actions_destroy", &[WORD], Type::Unit),
                ("cmd_same_terminal", &[], Type::Scalar(Scalar::Bool)),
                ("cmd_spawn", &[WORD, WORD, WORD, WORD], Type::Scalar(long)),
                ("cmd_wait_child", &[long, WORD], Type::Scalar(long)),
                ("cmd_retain_reply", &[WORD], Type::Unit),
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
            ],
        );
        body.push_str(&functions);
        for (name, mode) in [
            ("command", 0),
            ("command_status", 1),
            ("command_progress", 2),
            ("terminal_width", 3),
        ] {
            let call = if mode == 3 {
                "@__vita_rt_process_terminal_width(i64 %source, i64 %len, i64 %slot)".to_owned()
            } else {
                format!("@__vita_rt_process_request(i64 {mode}, i64 %source, i64 %len, i64 %slot)")
            };
            writeln!(
                body,
                "define internal ptr @__vita_std_{name}(ptr %input, i64 %len, ptr %out) {{
                  %source = ptrtoint ptr %input to i64
                  %slot = ptrtoint ptr %out to i64
                  %addr = call i64 {call}
                  %p = inttoptr i64 %addr to ptr
                  ret ptr %p
}}"
            )
            .unwrap();
        }
        body
    })
}
pub fn interpreter_ir() -> String {
    let body = native_bridge().replace(
        "define internal ptr @__vita_std_",
        "define hidden ptr @__vita_std_",
    );
    bootstrap::host_object_ir(&body)
}
