use crate::bootstrap;
use std::{fmt::Write, sync::OnceLock};

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let mut body = include_str!("process_abi.ll").to_owned();
        let functions = crate::bootstrap::modules::PROCESS.lower();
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
