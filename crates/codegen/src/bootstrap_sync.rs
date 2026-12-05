use crate::bootstrap::{WORD, lower};
use std::{fmt::Write, sync::OnceLock};
use vita_core::ir::{Scalar, Type};

const I64: Scalar = Scalar::Integer {
    bits: 64,
    signed: true,
};

fn sync() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        lower(
            include_str!("../../../runtime/bootstrap/sync.vita"),
            "sync",
            &[
                ("sync_allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("sync_tls_get", &[], Type::Scalar(WORD)),
                ("sync_tls_set", &[WORD], Type::Unit),
                ("sync_load_integer", &[WORD], Type::Scalar(I64)),
                ("sync_store_integer", &[WORD, I64], Type::Unit),
                ("sync_unsigned", &[I64], Type::Scalar(WORD)),
                ("sync_lock_init", &[WORD, WORD], Type::Unit),
                ("sync_lock_destroy", &[WORD], Type::Unit),
                ("sync_lock", &[WORD], Type::Unit),
                ("sync_unlock", &[WORD], Type::Unit),
                ("sync_invalid_transition", &[], Type::Unit),
                ("sync_atomic_load", &[WORD], Type::Scalar(I64)),
                ("sync_atomic_store", &[WORD, I64], Type::Unit),
                (
                    "sync_atomic_cas",
                    &[WORD, I64, I64],
                    Type::Scalar(Scalar::Bool),
                ),
            ],
        )
        .replace("@__vita_raw_sync_load_integer(", "@__vita_raw_load_word(")
        .replace("@__vita_raw_sync_store_integer(", "@__vita_raw_store_word(")
    })
}

fn thread() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        lower(
            include_str!("../../../runtime/bootstrap/thread.vita"),
            "thread",
            &[
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("thread_registry_current", &[], Type::Scalar(WORD)),
                ("thread_registry_swap", &[WORD], Type::Scalar(WORD)),
                ("thread_load_integer", &[WORD], Type::Scalar(I64)),
                ("thread_store_integer", &[WORD, I64], Type::Unit),
                ("thread_invoke", &[WORD, WORD, I64], Type::Scalar(I64)),
                ("thread_spawn", &[WORD, WORD], Type::Scalar(I64)),
                ("thread_join", &[WORD], Type::Unit),
            ],
        )
        .replace(
            "@__vita_raw_thread_registry_current(",
            "@__vita_rt_sync_sync_current(",
        )
        .replace(
            "@__vita_raw_thread_registry_swap(",
            "@__vita_rt_sync_sync_swap(",
        )
        .replace("@__vita_raw_thread_load_integer(", "@__vita_raw_load_word(")
        .replace(
            "@__vita_raw_thread_store_integer(",
            "@__vita_raw_store_word(",
        )
    })
}

pub(super) fn emit(out: &mut String, threads: bool, split_entry: Option<bool>) {
    match split_entry {
        Some(false) => {
            out.push_str("@__vita_sync_registry = external hidden thread_local global ptr\n")
        }
        Some(true) => {} // The common hosted emitter defines this shared global.
        None => out.push_str("@__vita_sync_registry = internal thread_local global ptr null\n"),
    }
    out.push_str(include_str!("sync_abi.ll"));
    out.push_str(sync());
    if threads {
        out.push_str(include_str!("thread_abi.ll"));
        out.push_str(thread());
    }
}

pub fn interpreter_ir() -> String {
    let mut fragment = String::new();
    emit(&mut fragment, true, None);
    for name in ["sync_create", "sync_swap", "sync_destroy", "sync_dispatch"] {
        let internal = format!("@__vita_rt_sync_{name}(");
        let export = format!("@__vita_{name}(");
        fragment = fragment.replace(&internal, &export);
        fragment = fragment
            .replace(
                &format!("define internal i64 {export}"),
                &format!("define i64 {export}"),
            )
            .replace(
                &format!("define internal void {export}"),
                &format!("define void {export}"),
            );
    }
    writeln!(
        fragment,
        "define i64 @__vita_parallel_interpreted(i64 %callback, i64 %context, i64 %values, i64 %registry) {{\n  %task = alloca [5 x i64], align 8\n  %task_address = ptrtoint ptr %task to i64\n  %error = call i64 @__vita_rt_thread_parallel_pair_scoped(i64 %callback, i64 %context, i64 %values, i64 %registry, i64 %task_address)\n  ret i64 %error\n}}"
    )
    .unwrap();
    crate::bootstrap::host_object_ir(&fragment)
}
