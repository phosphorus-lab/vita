use std::sync::OnceLock;

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let body = crate::bootstrap::modules::HOST_SERVICES.lower();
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
            "try_replace",
            "file_try_read",
            "file_read_bytes",
            "file_read_bytes_raw",
            "file_sync",
            "file_sync_dir",
            "file_append",
            "file_list_dir",
            "file_open",
            "file_handle_read",
            "file_handle_read_raw",
            "file_handle_write",
            "file_handle_seek",
            "file_handle_sync",
            "file_handle_close",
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
            let registry = name == "file_open" || name.starts_with("file_handle_");
            let lock = if registry {
                "call void @__vita_file_lock()"
            } else {
                ""
            };
            let unlock = if registry {
                "call void @__vita_file_unlock()"
            } else {
                ""
            };
            use std::fmt::Write as _;
            writeln!(
                ir,
                "define internal ptr @__vita_std_{name}(ptr %input, i64 %length, ptr %out) {{
  %address = ptrtoint ptr %input to i64
  %result_out = ptrtoint ptr %out to i64
  {lock}
  %result = call i64 @__vita_rt_host_services_{policy}(i64 %address, i64 %length, i64 %result_out)
  {unlock}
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
        let body = crate::bootstrap::modules::BYTES.lower();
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
        "declare i32 @fflush(ptr)\n{body}{}{}",
        hex_kernel(),
        include_str!("hex_interpreter.ll"),
    ))
}
