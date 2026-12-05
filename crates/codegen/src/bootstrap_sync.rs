use std::{fmt::Write, sync::OnceLock};

fn sync() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        crate::bootstrap::modules::SYNC
            .lower()
            .replace("@__vita_raw_sync_load_integer(", "@__vita_raw_load_word(")
            .replace("@__vita_raw_sync_store_integer(", "@__vita_raw_store_word(")
    })
}

fn thread() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        crate::bootstrap::modules::THREAD
            .lower()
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
