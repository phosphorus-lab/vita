//! The bootstrap build and editor share exactly one set of per-module ABI declarations.
use super::{WIDE, WORD};
use std::path::Path;
use vita_core::{
    diagnostic::{Diagnostic, Span},
    ir::{Program, Scalar, Scalar::Bool, Type},
};

const I32: Scalar = Scalar::Integer {
    bits: 32,
    signed: true,
};
const I64: Scalar = Scalar::Integer {
    bits: 64,
    signed: true,
};

pub struct Module {
    name: &'static str,
    source: &'static str,
    bindings: &'static [(&'static str, &'static [Scalar], Type)],
}

impl Module {
    pub fn bindings(&self) -> &[(&'static str, &[Scalar], Type)] {
        self.bindings
    }

    pub(crate) fn lower(&self) -> String {
        super::lower(self.source, self.name, self.bindings)
    }

    pub fn check(
        &self,
        source: &str,
        observe: &dyn Fn(&str, Span, &Type),
    ) -> Result<Program, Diagnostic> {
        super::check::compile(source, self.bindings, observe).map(|(program, _)| program)
    }
}

pub fn for_path(path: &Path) -> Option<&'static Module> {
    let path = path.canonicalize().ok()?;
    let dir = path.parent()?;
    if !dir.ends_with("runtime/bootstrap") || path.extension()? != "vita" {
        return None;
    }
    // Identify a Vita source checkout, including one outside the compiler's build directory.
    let root = dir.parent()?.parent()?;
    if !root.join("crates/codegen/src/bootstrap.rs").is_file() {
        return None;
    }
    let name = path.file_stem()?.to_str()?;
    MODULES.iter().copied().find(|module| module.name == name)
}

const MODULES: &[&Module] = &[
    &BYTES,
    &FFI,
    &HOST_SERVICES,
    &MEMORY,
    &NETWORK,
    &OCTETS,
    &PRIMITIVES,
    &UNICODE_CASE,
    &PROCESS,
    &QUAD,
    &STACK,
    &SYNC,
    &TEXT,
    &THREAD,
];

pub(crate) static BYTES: Module = Module {
    name: "bytes",
    source: include_str!("../../../../runtime/bootstrap/bytes.vita"),
    bindings: &[
        ("hex_load_byte", &[WORD], Type::Scalar(WORD)),
        ("hex_store_byte", &[WORD, WORD], Type::Unit),
    ],
};

pub(crate) static OCTETS: Module = Module {
    name: "octets",
    source: include_str!("../../../../runtime/bootstrap/octets.vita"),
    bindings: &[
        ("octets_allocate", &[WORD], Type::Scalar(WORD)),
        ("octets_load", &[WORD], Type::Scalar(WORD)),
        ("octets_store", &[WORD, WORD], Type::Unit),
        ("octets_zero_fill", &[WORD, WORD], Type::Unit),
        ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
        ("store_word", &[WORD, WORD], Type::Unit),
        ("make_text", &[WORD, WORD], Type::Scalar(WIDE)),
        ("load_word", &[WORD], Type::Scalar(WORD)),
        ("octets_release", &[WIDE], Type::Unit),
    ],
};

pub(crate) static FFI: Module = Module {
    name: "ffi",
    source: include_str!("../../../../runtime/bootstrap/ffi.vita"),
    bindings: &[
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
};

pub(crate) static HOST_SERVICES: Module = Module {
    name: "host_services",
    source: include_str!("../../../../runtime/bootstrap/host_services.vita"),
    bindings: &[
        ("entropy_read", &[WORD, WORD], Type::Scalar(I64)),
        ("write_bytes", &[I32, WORD, WORD], Type::Scalar(I64)),
        ("close_file", &[I32], Type::Scalar(I32)),
        ("sync_file", &[I32], Type::Scalar(I32)),
        ("seek_file", &[I32, I64], Type::Scalar(I64)),
        ("open_directory", &[WORD], Type::Scalar(WORD)),
        ("next_directory_name", &[WORD], Type::Scalar(WORD)),
        ("close_directory", &[WORD], Type::Scalar(I32)),
        ("file_registry", &[], Type::Scalar(WORD)),
        ("file_load", &[WORD], Type::Scalar(WORD)),
        ("file_store", &[WORD, WORD], Type::Unit),
        ("file_descriptor", &[WORD], Type::Scalar(I32)),
        ("file_unsigned", &[I32], Type::Scalar(WORD)),
        ("file_next_handle", &[], Type::Scalar(WORD)),
        ("last_error", &[], Type::Scalar(I32)),
        ("as_word", &[I64], Type::Scalar(WORD)),
        ("read_byte", &[WORD], Type::Scalar(WORD)),
        ("replacement_mode", &[WORD], Type::Scalar(I32)),
        ("set_mode", &[I32, I32], Type::Scalar(I32)),
        ("discard_file", &[WORD], Type::Unit),
        ("rename_file", &[WORD, WORD], Type::Scalar(I32)),
        ("try_allocate", &[WORD], Type::Scalar(WORD)),
        ("deallocate", &[WORD], Type::Unit),
        ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
        ("write_byte", &[WORD, WORD], Type::Unit),
        ("reply", &[WORD, WORD, WORD], Type::Scalar(WORD)),
        ("retain_buffer", &[WORD], Type::Unit),
        ("host_fail", &[WORD], Type::Unit),
        ("host_error", &[WORD, WORD, I32], Type::Unit),
        ("host_report", &[WORD, WORD, I32], Type::Unit),
        ("signed_word", &[WORD], Type::Scalar(I64)),
        ("cstr_length", &[WORD], Type::Scalar(WORD)),
        ("current_directory", &[], Type::Scalar(WORD)),
        ("resolve_path", &[WORD], Type::Scalar(WORD)),
        ("executable_path", &[], Type::Scalar(WORD)),
        ("stat_mode", &[WORD], Type::Scalar(I32)),
        ("fstat_mode", &[I32], Type::Scalar(I32)),
        ("mkdir_os", &[WORD], Type::Scalar(I32)),
        ("open_file", &[WORD, I32, I32], Type::Scalar(I32)),
        ("reallocate", &[WORD, WORD], Type::Scalar(WORD)),
        ("read_bytes", &[I32, WORD, WORD], Type::Scalar(I64)),
        ("tempdir", &[WORD], Type::Scalar(WORD)),
        ("private_directory", &[WORD], Type::Scalar(I32)),
        ("rmdir_os", &[WORD], Type::Scalar(I32)),
        ("unlink_os", &[WORD], Type::Scalar(I32)),
        ("directory_locked", &[], Type::Scalar(Bool)),
        ("mark_directory_locked", &[], Type::Unit),
        ("lock_file", &[I32], Type::Scalar(I32)),
        ("rename_noreplace", &[WORD, WORD], Type::Scalar(I32)),
        ("arg_count", &[], Type::Scalar(I64)),
        ("arg_value", &[I64], Type::Scalar(WORD)),
        ("format_errno", &[WORD, I32], Type::Scalar(WORD)),
        ("format_int", &[WORD, I64], Type::Scalar(WORD)),
        ("get_env", &[WORD], Type::Scalar(WORD)),
        ("executable_os", &[WORD], Type::Scalar(Bool)),
        ("set_env", &[WORD, WORD], Type::Scalar(I32)),
        ("unset_env", &[WORD], Type::Scalar(I32)),
        ("print_stderr", &[WORD, WORD], Type::Unit),
        ("exit_os", &[I64], Type::Unit),
    ],
};

pub(crate) static MEMORY: Module = Module {
    name: "memory",
    source: include_str!("../../../../runtime/bootstrap/memory.vita"),
    bindings: &[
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
};

pub(crate) static NETWORK: Module = Module {
    name: "network",
    source: include_str!("../../../../runtime/bootstrap/network.vita"),
    bindings: &[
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
        ("net_signed", &[WORD], Type::Scalar(I64)),
        ("net_unsigned", &[I64], Type::Scalar(WORD)),
        (
            "net_getaddrinfo",
            &[WORD, WORD, WORD, WORD],
            Type::Scalar(WORD),
        ),
        ("net_freeaddrinfo", &[WORD], Type::Unit),
        (
            "net_nameinfo",
            &[WORD, WORD, WORD],
            Type::Scalar(Scalar::Bool),
        ),
        ("net_socket", &[WORD, WORD, WORD], Type::Scalar(I64)),
        ("net_reuse", &[I64], Type::Unit),
        ("net_bind", &[I64, WORD, WORD], Type::Scalar(I64)),
        ("net_connect", &[I64, WORD, WORD], Type::Scalar(I64)),
        ("net_listen", &[I64, WORD], Type::Scalar(I64)),
        ("net_accept", &[I64, WORD], Type::Scalar(I64)),
        ("net_errno", &[], Type::Scalar(I64)),
        ("net_getsockname", &[I64, WORD], Type::Scalar(Scalar::Bool)),
        ("net_send", &[I64, WORD, WORD, WORD], Type::Scalar(I64)),
        (
            "net_sendto",
            &[I64, WORD, WORD, WORD, WORD, WORD],
            Type::Scalar(I64),
        ),
        ("net_recv", &[I64, WORD, WORD, WORD], Type::Scalar(I64)),
        ("net_poll_setup", &[WORD, WORD, I64, WORD], Type::Unit),
        ("net_poll_descriptor", &[WORD, WORD], Type::Scalar(I64)),
        ("net_poll_events", &[WORD, WORD], Type::Scalar(WORD)),
        ("net_poll_wait", &[WORD, WORD, I64], Type::Scalar(I64)),
        ("net_close_fd", &[I64], Type::Scalar(I64)),
    ],
};

pub(crate) static PRIMITIVES: Module = Module {
    name: "primitives",
    source: include_str!("../../../../runtime/bootstrap/primitives.vita"),
    bindings: &[
        ("allocate", &[WORD], Type::Scalar(WORD)),
        ("deallocate", &[WORD], Type::Unit),
        ("load_word", &[WORD], Type::Scalar(WORD)),
        ("store_word", &[WORD, WORD], Type::Unit),
        ("load_wide", &[WORD], Type::Scalar(WIDE)),
        ("store_wide", &[WORD, WIDE], Type::Unit),
        ("load_byte", &[WORD], Type::Scalar(WORD)),
        ("store_byte", &[WORD, WORD], Type::Unit),
        ("narrow_word", &[WIDE], Type::Scalar(WORD)),
        ("widen_word", &[WORD], Type::Scalar(WIDE)),
        ("text_descriptor", &[WORD, WORD], Type::Scalar(WIDE)),
        ("primitive_copy_bytes", &[WORD, WORD, WORD], Type::Unit),
        (
            "find_bytes",
            &[WORD, WORD, WORD, WORD, WORD],
            Type::Scalar(WORD),
        ),
        ("primitive_allocation_failure", &[], Type::Unit),
        ("parse_float", &[WORD, WORD, WORD], Type::Scalar(WORD)),
        ("format_float", &[WORD, WIDE, WORD], Type::Scalar(WORD)),
    ],
};

pub(crate) static UNICODE_CASE: Module = Module {
    name: "unicode_case",
    source: include_str!("../../../../runtime/bootstrap/unicode_case.vita"),
    bindings: &[
        ("case_entry", &[WORD], Type::Scalar(WORD)),
        ("case_mapping", &[WORD, Bool], Type::Scalar(WORD)),
        ("load_byte", &[WORD], Type::Scalar(WORD)),
        ("store_byte", &[WORD, WORD], Type::Unit),
        ("case_new_text", &[WORD], Type::Scalar(WORD)),
        ("primitive_copy_bytes", &[WORD, WORD, WORD], Type::Unit),
        ("text_descriptor", &[WORD, WORD], Type::Scalar(WIDE)),
    ],
};

pub(crate) static PROCESS: Module = Module {
    name: "process",
    source: include_str!("../../../../runtime/bootstrap/process.vita"),
    bindings: &[
        ("cmd_byte", &[WORD], Type::Scalar(WORD)),
        ("cmd_put_byte", &[WORD, WORD], Type::Unit),
        ("cmd_c_length", &[WORD], Type::Scalar(WORD)),
        ("cmd_write_stderr", &[WORD, WORD], Type::Scalar(I64)),
        ("cmd_os_error", &[], Type::Scalar(I64)),
        ("cmd_leave", &[I64], Type::Unit),
        ("cmd_error_message", &[I64], Type::Scalar(WORD)),
        ("cmd_columns", &[WORD], Type::Scalar(WORD)),
        ("cmd_open_locale", &[WORD], Type::Scalar(WORD)),
        ("cmd_language_codeset", &[WORD], Type::Scalar(WORD)),
        ("cmd_equal", &[WORD, WORD], Type::Scalar(Scalar::Bool)),
        ("cmd_close_locale", &[WORD], Type::Unit),
        ("cmd_environment", &[WORD], Type::Scalar(WORD)),
        ("cmd_poll_read", &[I64, I64], Type::Scalar(I64)),
        ("cmd_read_fd", &[I64, WORD, WORD], Type::Scalar(I64)),
        ("cmd_close_fd", &[I64], Type::Unit),
        ("cmd_word", &[I64], Type::Scalar(WORD)),
        ("cmd_flush_output", &[], Type::Scalar(I64)),
        ("cmd_progress_open", &[WORD], Type::Scalar(I64)),
        ("cmd_progress_read", &[I64], Type::Scalar(WORD)),
        ("cmd_make_pipe", &[WORD], Type::Scalar(I64)),
        ("cmd_load_int", &[WORD], Type::Scalar(I64)),
        ("cmd_actions_init", &[WORD], Type::Scalar(I64)),
        ("cmd_actions_dup", &[WORD, I64, I64], Type::Scalar(I64)),
        ("cmd_actions_destroy", &[WORD], Type::Unit),
        ("cmd_same_terminal", &[], Type::Scalar(Scalar::Bool)),
        ("cmd_spawn", &[WORD, WORD, WORD, WORD], Type::Scalar(I64)),
        ("cmd_wait_child", &[I64, WORD], Type::Scalar(I64)),
        ("cmd_retain_reply", &[WORD], Type::Unit),
        ("allocate", &[WORD], Type::Scalar(WORD)),
        ("deallocate", &[WORD], Type::Unit),
        ("store_word", &[WORD, WORD], Type::Unit),
        ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
    ],
};

pub(crate) static QUAD: Module = Module {
    name: "quad",
    source: include_str!("../../../../runtime/bootstrap/quad.vita"),
    bindings: &[
        ("quad_load_byte", &[WORD], Type::Scalar(WORD)),
        ("quad_load_wide", &[WORD], Type::Scalar(WIDE)),
        ("quad_from_text", &[WORD, WORD], Type::Scalar(WORD)),
        ("quad_add", &[WIDE, WIDE], Type::Scalar(WIDE)),
        ("quad_sub", &[WIDE, WIDE], Type::Scalar(WIDE)),
        ("quad_mul", &[WIDE, WIDE], Type::Scalar(WIDE)),
        ("quad_div", &[WIDE, WIDE], Type::Scalar(WIDE)),
    ],
};

pub(crate) static STACK: Module = Module {
    name: "stack",
    source: include_str!("../../../../runtime/bootstrap/stack.vita"),
    bindings: &[
        ("current_thread", &[], Type::Scalar(WORD)),
        ("thread_attributes", &[WORD, WORD], Type::Scalar(I32)),
        ("attribute_stack", &[WORD, WORD, WORD], Type::Scalar(I32)),
        ("destroy_attributes", &[WORD], Type::Unit),
        ("load_word", &[WORD], Type::Scalar(WORD)),
    ],
};

pub(crate) static SYNC: Module = Module {
    name: "sync",
    source: include_str!("../../../../runtime/bootstrap/sync.vita"),
    bindings: &[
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
};

pub(crate) static TEXT: Module = Module {
    name: "text",
    source: include_str!("../../../../runtime/bootstrap/text.vita"),
    bindings: &[
        ("allocate", &[WORD], Type::Scalar(WORD)),
        ("deallocate", &[WORD], Type::Unit),
        ("load_word", &[WORD], Type::Scalar(WORD)),
        ("store_word", &[WORD, WORD], Type::Unit),
        ("copy_bytes", &[WORD, WORD, WORD], Type::Unit),
        ("text_address", &[WIDE], Type::Scalar(WORD)),
        ("load_byte", &[WORD], Type::Scalar(WORD)),
        ("make_text", &[WORD, WORD], Type::Scalar(WIDE)),
    ],
};

pub(crate) static THREAD: Module = Module {
    name: "thread",
    source: include_str!("../../../../runtime/bootstrap/thread.vita"),
    bindings: &[
        ("load_word", &[WORD], Type::Scalar(WORD)),
        ("store_word", &[WORD, WORD], Type::Unit),
        ("thread_registry_current", &[], Type::Scalar(WORD)),
        ("thread_registry_swap", &[WORD], Type::Scalar(WORD)),
        ("thread_load_integer", &[WORD], Type::Scalar(I64)),
        ("thread_store_integer", &[WORD, I64], Type::Unit),
        ("thread_invoke", &[WORD, WORD, I64], Type::Scalar(I64)),
        ("thread_spawn", &[WORD, WORD], Type::Scalar(I64)),
        ("allocate", &[WORD], Type::Scalar(WORD)),
        ("deallocate", &[WORD], Type::Unit),
        ("thread_group_spawn", &[WORD, WORD], Type::Scalar(I64)),
        ("sync_lock_init", &[WORD, WORD], Type::Unit),
        ("sync_lock_destroy", &[WORD], Type::Unit),
        ("sync_lock", &[WORD], Type::Unit),
        ("sync_unlock", &[WORD], Type::Unit),
        ("thread_join", &[WORD], Type::Unit),
    ],
};
