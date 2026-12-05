use std::fmt::Write;
use std::sync::OnceLock;

use vita_core::ir::{Scalar, Type};

use crate::bootstrap::{WORD, host_object_ir, lower};

const LONG: Scalar = Scalar::Integer {
    bits: 64,
    signed: true,
};

pub(super) fn native_bridge() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let mut ir = include_str!("network_abi.ll").to_owned();
        ir.push_str(&lower(
            include_str!("../../../runtime/bootstrap/network.vita"),
            "network",
            &[
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
                ("net_registry", &[], Type::Scalar(WORD)),
                ("net_retain", &[WORD], Type::Unit),
                ("net_strlen", &[WORD], Type::Scalar(WORD)),
                ("net_entropy", &[WORD], Type::Scalar(Scalar::Bool)),
                ("net_byte", &[WORD], Type::Scalar(WORD)),
                ("net_store_byte", &[WORD, WORD], Type::Unit),
                ("net_load_int", &[WORD], Type::Scalar(WORD)),
                ("net_signed", &[WORD], Type::Scalar(LONG)),
                ("net_unsigned", &[LONG], Type::Scalar(WORD)),
                ("net_getaddrinfo", &[WORD, WORD, WORD, WORD], Type::Scalar(WORD)),
                ("net_freeaddrinfo", &[WORD], Type::Unit),
                ("net_nameinfo", &[WORD, WORD, WORD], Type::Scalar(Scalar::Bool)),
                ("net_socket", &[WORD, WORD, WORD], Type::Scalar(LONG)),
                ("net_reuse", &[LONG], Type::Unit),
                ("net_bind", &[LONG, WORD, WORD], Type::Scalar(LONG)),
                ("net_connect", &[LONG, WORD, WORD], Type::Scalar(LONG)),
                ("net_listen", &[LONG, WORD], Type::Scalar(LONG)),
                ("net_accept", &[LONG, WORD], Type::Scalar(LONG)),
                ("net_errno", &[], Type::Scalar(LONG)),
                ("net_getsockname", &[LONG, WORD], Type::Scalar(Scalar::Bool)),
                ("net_send", &[LONG, WORD, WORD, WORD], Type::Scalar(LONG)),
                ("net_sendto", &[LONG, WORD, WORD, WORD, WORD, WORD], Type::Scalar(LONG)),
                ("net_recv", &[LONG, WORD, WORD, WORD], Type::Scalar(LONG)),
                ("net_close_fd", &[LONG], Type::Scalar(LONG)),
            ],
        ));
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
            "local_port",
            "tcp_send",
            "udp_send",
            "tcp_recv",
            "udp_recv",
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
