//! Process-wide host services are available only to the explicit CLI run path.
use std::rc::Rc;

pub(crate) struct Host {
    #[cfg(vita_host_stdlib)]
    args: Vec<std::ffi::CString>,
    #[cfg(vita_host_stdlib)]
    sync: platform::SyncRegistry,
    #[cfg(vita_host_stdlib)]
    sockets: std::sync::Mutex<platform::SocketRegistry>,
}

impl Host {
    pub(crate) fn new(source: &str, args: &[String]) -> Result<Self, String> {
        #[cfg(vita_host_stdlib)]
        {
            let args = std::iter::once(source)
                .chain(args.iter().map(String::as_str))
                .map(|arg| std::ffi::CString::new(arg).map_err(|_| "guest argument contains NUL"))
                .collect::<Result<Vec<_>, _>>()?;
            if i32::try_from(args.len()).is_err() {
                return Err("too many guest arguments".into());
            }
            Ok(Self {
                args,
                sync: platform::SyncRegistry::new(),
                sockets: std::sync::Mutex::default(),
            })
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (source, args);
            Ok(Self {})
        }
    }

    pub(super) fn text(&self, symbol: &str, input: &str) -> Result<Option<Rc<str>>, String> {
        #[cfg(vita_host_stdlib)]
        {
            if symbol == "__vita_std_sync" {
                return self.sync.call(input).map(Some);
            }
            platform::text(symbol, input, &self.args, &self.sockets)
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (symbol, input);
            Ok(None)
        }
    }
}

#[cfg(vita_host_stdlib)]
mod platform {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::rc::Rc;
    use std::sync::Mutex;

    type Binding = unsafe extern "C" fn(*const c_char, usize, *mut usize) -> *const c_char;

    unsafe extern "C" {
        static mut __vita_host_argc: c_int;
        static mut __vita_host_argv: *const *const c_char;
        fn __vita_host_release();
        fn __vita_sync_create() -> *mut c_void;
        fn __vita_sync_swap(registry: *mut c_void) -> *mut c_void;
        fn __vita_sync_destroy(registry: *mut c_void);
        fn __vita_std_sync(input: *const c_char, length: usize, out: *mut usize) -> *const c_char;
        fn __vita_net_swap(registry: *mut c_void) -> *mut c_void;
        fn __vita_net_cleanup(registry: *mut c_void);
    }

    macro_rules! bindings {
        ($($name:ident),+ $(,)?) => {
            unsafe extern "C" {
                $(fn $name(input: *const c_char, length: usize, out: *mut usize) -> *const c_char;)+
            }

            fn binding(symbol: &str) -> Option<Binding> {
                match symbol {
                    $(stringify!($name) => Some($name),)+
                    _ => None,
                }
            }
        }
    }

    bindings!(
        __vita_std_thread_count,
        __vita_std_absolute,
        __vita_std_arg,
        __vita_std_argc,
        __vita_std_command,
        __vita_std_command_status,
        __vita_std_command_progress,
        __vita_std_terminal_width,
        __vita_std_create,
        __vita_std_cwd,
        __vita_std_ensure_dir,
        __vita_std_env,
        __vita_std_error,
        __vita_std_executable,
        __vita_std_exists,
        __vita_std_exit,
        __vita_std_is_dir,
        __vita_std_is_file,
        __vita_std_lock_directory,
        __vita_std_mkdir,
        __vita_std_move_file,
        __vita_std_publish_dir,
        __vita_std_read,
        __vita_std_remove_dir,
        __vita_std_remove_file,
        __vita_std_replace,
        __vita_std_temp_dir,
        __vita_std_which,
        __vita_std_bytes_hex_normalize,
        __vita_std_bytes_zero,
        __vita_std_bytes_utf8_encode,
        __vita_std_bytes_utf8_decode,
        __vita_std_bytes_base64_encode,
        __vita_std_bytes_base64_decode,
        __vita_std_env_lookup,
        __vita_std_env_has,
        __vita_std_env_set,
        __vita_std_env_unset,
        __vita_std_time_wall,
        __vita_std_time_monotonic,
        __vita_std_time_sleep,
        __vita_std_time_utc,
        __vita_std_random_secure,
        __vita_std_net_resolve,
        __vita_std_net_tcp_connect,
        __vita_std_net_tcp_listen,
        __vita_std_net_udp_bind,
        __vita_std_net_tcp_accept,
        __vita_std_net_local_port,
        __vita_std_net_tcp_send,
        __vita_std_net_udp_send,
        __vita_std_net_tcp_recv,
        __vita_std_net_udp_recv,
        __vita_std_net_close,
    );

    pub(super) struct SyncRegistry(*mut c_void);

    // The C registry protects its handle table and each resource internally.
    // Scoped workers borrow it, so destruction can only follow their joins.
    unsafe impl Sync for SyncRegistry {}
    unsafe impl Send for SyncRegistry {}

    impl SyncRegistry {
        pub(super) fn new() -> Self {
            Self(unsafe { __vita_sync_create() })
        }

        pub(super) fn call(&self, input: &str) -> Result<Rc<str>, String> {
            let mut length = 0;
            // Both the installed registry pointer and the result scratch are thread-local.
            unsafe {
                let previous = __vita_sync_swap(self.0);
                let data = __vita_std_sync(input.as_ptr().cast(), input.len(), &mut length);
                __vita_sync_swap(previous);
                let result = std::str::from_utf8(std::slice::from_raw_parts(data.cast(), length))
                    .map(Rc::from)
                    .map_err(|_| "invalid synchronization result".into());
                __vita_host_release();
                result
            }
        }
    }

    impl Drop for SyncRegistry {
        fn drop(&mut self) {
            unsafe { __vita_sync_destroy(self.0) }
        }
    }

    #[derive(Default)]
    pub(super) struct SocketRegistry(*mut c_void);

    // SAFETY: An owned C registry has no thread affinity. The host binding
    // lock covers all access while it is installed in the C runtime.
    unsafe impl Send for SocketRegistry {}

    impl Drop for SocketRegistry {
        fn drop(&mut self) {
            // SAFETY: No callback can access the registry once its owner drops.
            unsafe { __vita_net_cleanup(self.0) };
        }
    }

    // Serialize access to process state and the installed socket registry.
    // Worker synchronization uses its own registry and thread-local result scratch.
    static LOCK: Mutex<()> = Mutex::new(());

    pub(super) fn text(
        symbol: &str,
        input: &str,
        args: &[CString],
        sockets: &Mutex<SocketRegistry>,
    ) -> Result<Option<Rc<str>>, String> {
        let Some(call) = binding(symbol) else {
            return Ok(None);
        };
        let argv = matches!(symbol, "__vita_std_arg" | "__vita_std_argc").then(|| {
            args.iter()
                .map(|arg| arg.as_ptr())
                .chain(std::iter::once(std::ptr::null()))
                .collect::<Vec<_>>()
        });
        let _guard = LOCK
            .lock()
            .map_err(|_| "hosted standard library lock poisoned")?;
        let mut registry = if symbol.starts_with("__vita_std_net_") {
            Some(
                sockets
                    .lock()
                    .map_err(|_| "socket registry lock poisoned")?,
            )
        } else {
            None
        };
        let mut length = 0;
        // SAFETY: The lock covers the C globals, the input and argv live for
        // the call, and we copy the trusted C result before releasing it.
        unsafe {
            if let Some(argv) = &argv {
                __vita_host_argc = args.len() as c_int;
                __vita_host_argv = argv.as_ptr();
            }
            let previous_registry = registry.as_mut().map(|owner| __vita_net_swap(owner.0));
            let pointer = call(input.as_ptr().cast(), input.len(), &mut length);
            if let Some((owner, previous)) = registry.as_mut().zip(previous_registry) {
                owner.0 = __vita_net_swap(previous);
            }
            let result = std::str::from_utf8(std::slice::from_raw_parts(pointer.cast(), length))
                .map(Rc::from)
                .map_err(|_| "invalid text returned by hosted standard library".into());
            __vita_host_release();
            if argv.is_some() {
                __vita_host_argc = 0;
                __vita_host_argv = std::ptr::null();
            }
            result.map(Some)
        }
    }
}
