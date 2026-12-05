use std::sync::OnceLock;

use vita_core::ir::{Scalar, Type};

use crate::bootstrap::{WORD, lower};

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let int = Scalar::Integer {
            bits: 32,
            signed: true,
        };
        let long = Scalar::Integer {
            bits: 64,
            signed: true,
        };
        let bool_type = Scalar::Bool;
        let body = lower(
            include_str!("../../../runtime/bootstrap/host_services.vita"),
            "host_services",
            &[
                ("entropy_read", &[WORD, WORD], Type::Scalar(long)),
                ("write_bytes", &[int, WORD, WORD], Type::Scalar(long)),
                ("close_file", &[int], Type::Scalar(int)),
                ("last_error", &[], Type::Scalar(int)),
                ("as_word", &[long], Type::Scalar(WORD)),
                ("read_byte", &[WORD], Type::Scalar(WORD)),
                ("replacement_mode", &[WORD], Type::Scalar(int)),
                ("set_mode", &[int, int], Type::Scalar(int)),
                ("discard_file", &[WORD], Type::Unit),
                ("rename_file", &[WORD, WORD], Type::Scalar(int)),
                ("try_allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
                ("write_byte", &[WORD, WORD], Type::Unit),
                ("reply", &[WORD, WORD, WORD], Type::Scalar(WORD)),
                ("retain_buffer", &[WORD], Type::Unit),
                ("host_fail", &[WORD], Type::Unit),
                ("host_error", &[WORD, WORD, int], Type::Unit),
                ("host_report", &[WORD, WORD, int], Type::Unit),
                ("signed_word", &[WORD], Type::Scalar(long)),
                ("cstr_length", &[WORD], Type::Scalar(WORD)),
                ("current_directory", &[], Type::Scalar(WORD)),
                ("resolve_path", &[WORD], Type::Scalar(WORD)),
                ("stat_mode", &[WORD], Type::Scalar(int)),
                ("fstat_mode", &[int], Type::Scalar(int)),
                ("mkdir_os", &[WORD], Type::Scalar(int)),
                ("open_file", &[WORD, int, int], Type::Scalar(int)),
                ("reallocate", &[WORD, WORD], Type::Scalar(WORD)),
                ("read_bytes", &[int, WORD, WORD], Type::Scalar(long)),
                ("tempfile", &[WORD], Type::Scalar(int)),
                ("tempdir", &[WORD], Type::Scalar(WORD)),
                ("rmdir_os", &[WORD], Type::Scalar(int)),
                ("unlink_os", &[WORD], Type::Scalar(int)),
                ("directory_locked", &[], Type::Scalar(bool_type)),
                ("mark_directory_locked", &[], Type::Unit),
                ("lock_file", &[int], Type::Scalar(int)),
                ("rename_noreplace", &[WORD, WORD], Type::Scalar(int)),
                ("arg_count", &[], Type::Scalar(long)),
                ("arg_value", &[long], Type::Scalar(WORD)),
                ("format_int", &[WORD, long], Type::Scalar(WORD)),
                ("get_env", &[WORD], Type::Scalar(WORD)),
                ("executable_os", &[WORD], Type::Scalar(bool_type)),
                ("set_env", &[WORD, WORD], Type::Scalar(int)),
                ("unset_env", &[WORD], Type::Scalar(int)),
                ("print_stderr", &[WORD, WORD], Type::Unit),
                ("exit_os", &[long], Type::Unit),
            ],
        );
        let mut ir = format!("{}\n{body}", include_str!("host_services_abi.ll"));
        for name in [
            "cwd",
            "absolute",
            "exists",
            "is_file",
            "is_dir",
            "mkdir",
            "ensure_dir",
            "read",
            "create",
            "replace",
            "temp_dir",
            "move_file",
            "remove_file",
            "remove_dir",
            "lock_directory",
            "publish_dir",
            "argc",
            "arg",
            "env",
            "executable",
            "which",
            "env_lookup",
            "env_has",
            "env_set",
            "env_unset",
            "random_secure",
            "error",
            "exit",
        ] {
            let policy = match name {
                "error" => "process_error",
                "exit" => "process_exit",
                _ => name,
            };
            use std::fmt::Write as _;
            writeln!(
                ir,
                "define internal ptr @__vita_std_{name}(ptr %input, i64 %length, ptr %out) {{
  %address = ptrtoint ptr %input to i64
  %result_out = ptrtoint ptr %out to i64
  %result = call i64 @__vita_rt_host_services_{policy}(i64 %address, i64 %length, i64 %result_out)
  %pointer = inttoptr i64 %result to ptr
  ret ptr %pointer
}}"
            )
            .unwrap();
        }
        ir
    })
}

pub(super) fn hex_kernel() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let body = lower(
            include_str!("../../../runtime/bootstrap/bytes.vita"),
            "bytes",
            &[
                ("hex_load_byte", &[WORD], Type::Scalar(WORD)),
                ("hex_store_byte", &[WORD, WORD], Type::Unit),
            ],
        );
        format!("{}\n{body}", include_str!("hex_abi.ll"))
    })
}

pub fn host_services_object_ir() -> String {
    let body = native_bridge()
        .replace(
            "define internal i32 @__vita_host_",
            "define hidden i32 @__vita_host_",
        )
        .replace(
            "define internal ptr @__vita_host_",
            "define hidden ptr @__vita_host_",
        )
        .replace(
            "define internal ptr @__vita_std_",
            "define hidden ptr @__vita_std_",
        )
        .replace(
            "define internal void @__vita_host_release",
            "define hidden void @__vita_host_release",
        )
        .replace(
            "define internal zeroext i1 @__vita_host_",
            "define hidden zeroext i1 @__vita_host_",
        );
    let body = body
        .replace(
            "@__vita_host_retained = internal",
            "@__vita_host_retained = hidden",
        )
        .replace("@__vita_host_argc = internal", "@__vita_host_argc = hidden")
        .replace("@__vita_host_argv = internal", "@__vita_host_argv = hidden");
    crate::bootstrap::host_object_ir(&format!(
        "{body}{}{}",
        hex_kernel(),
        include_str!("hex_interpreter.ll"),
    ))
}
