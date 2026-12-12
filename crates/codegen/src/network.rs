use crate::bootstrap::host_object_ir;
use std::fmt::Write;
use std::sync::OnceLock;

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let mut ir = include_str!("network_abi.ll").to_owned();
        ir.push_str(&crate::bootstrap::modules::NETWORK.lower());
        for name in ["bind", "connect"] {
            writeln!(
                ir,
                "define internal i64 @__vita_raw_net_{name}(i64 %descriptor, i64 %address, i64 %length) {{
                   %fd = trunc i64 %descriptor to i32
                   %ptr = inttoptr i64 %address to ptr
                   %len = trunc i64 %length to i32
                   %status = call i32 @{name}(i32 %fd, ptr %ptr, i32 %len)
                   %value = sext i32 %status to i64
                   ret i64 %value
}}"
            )
            .unwrap();
        }
        for name in ["send", "recv"] {
            writeln!(
                ir,
                "define internal i64 @__vita_raw_net_{name}(i64 %descriptor, i64 %address, i64 %size, i64 %flags) {{
                   %fd = trunc i64 %descriptor to i32
                   %ptr = inttoptr i64 %address to ptr
                   %mode = trunc i64 %flags to i32
                   %result = call i64 @{name}(i32 %fd, ptr %ptr, i64 %size, i32 %mode)
                   ret i64 %result
}}"
            )
            .unwrap();
        }
        for name in [
            "resolve",
            "tcp_connect",
            "tcp_listen",
            "udp_bind",
            "tcp_accept",
            "tcp_try_accept",
            "local_port",
            "tcp_send",
            "tcp_try_send",
            "udp_send",
            "tcp_recv",
            "tcp_try_recv",
            "udp_recv",
            "poll_many",
            "poll_ready",
            "close",
        ] {
            writeln!(
                ir,
                "define hidden ptr @__vita_std_net_{name}(ptr %input, i64 %length, ptr %out) {{
                   %address = ptrtoint ptr %input to i64
                   %result = ptrtoint ptr %out to i64
                   %value = call i64 @__vita_rt_network_{name}(i64 %address, i64 %length, i64 %result)
                   %pointer = inttoptr i64 %value to ptr
                   ret ptr %pointer
}}"
            )
            .unwrap();
        }
        ir
    })
}

pub fn interpreter_ir() -> String {
    host_object_ir(&format!(
        "@__vita_host_retained = external thread_local global ptr\n\
         declare zeroext i1 @__vita_host_entropy(ptr, i64)\n{}",
        native_bridge()
    ))
}
