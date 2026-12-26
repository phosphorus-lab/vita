//! Process-wide host services are available only to the explicit CLI run path.
use std::rc::Rc;

pub(crate) struct Host {
    #[cfg(vita_host_stdlib)]
    args: Vec<std::ffi::CString>,
    #[cfg(vita_host_stdlib)]
    sync: platform::SyncRegistry,
    #[cfg(vita_host_stdlib)]
    sockets: std::sync::Mutex<platform::SocketRegistry>,
    #[cfg(vita_host_stdlib)]
    files: std::sync::Mutex<platform::FileRegistry>,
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
                files: std::sync::Mutex::default(),
            })
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (source, args);
            Ok(Self {})
        }
    }

    pub(super) fn clock_gettime(&self, clock: i32) -> Option<[i64; 3]> {
        #[cfg(vita_host_stdlib)]
        {
            Some(platform::clock_gettime_call(clock))
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = clock;
            None
        }
    }

    pub(super) fn clock_nanosleep(&self, seconds: i64, nanos: i64) -> Option<[i64; 3]> {
        #[cfg(vita_host_stdlib)]
        {
            Some(platform::clock_nanosleep_call(seconds, nanos))
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (seconds, nanos);
            None
        }
    }

    pub(super) fn thread_count(&self) -> Option<u64> {
        #[cfg(vita_host_stdlib)]
        {
            unsafe extern "C" {
                fn sysconf(name: i32) -> i64;
            }
            // glibc's x86-64 Linux _SC_NPROCESSORS_ONLN is 84.
            Some(unsafe { sysconf(84) } as u64)
        }
        #[cfg(not(vita_host_stdlib))]
        {
            None
        }
    }

    #[cfg(vita_host_stdlib)]
    pub(super) fn sync_registry(&self) -> usize {
        self.sync.address()
    }

    pub(super) fn sync_dispatch(&self, args: [i64; 8]) -> Option<[i64; 4]> {
        #[cfg(vita_host_stdlib)]
        {
            Some(self.sync.dispatch(args))
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = args;
            None
        }
    }

    pub(super) fn bytes(&self, symbol: &str, input: &str) -> Result<Option<Rc<[u8]>>, String> {
        #[cfg(vita_host_stdlib)]
        {
            platform::reply(
                symbol,
                input,
                &self.args,
                &self.sockets,
                &self.files,
                |data| Ok(Rc::from(data)),
            )
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (symbol, input);
            Ok(None)
        }
    }

    pub(super) fn text(&self, symbol: &str, input: &str) -> Result<Option<Rc<str>>, String> {
        #[cfg(vita_host_stdlib)]
        {
            platform::reply(
                symbol,
                input,
                &self.args,
                &self.sockets,
                &self.files,
                |data| {
                    std::str::from_utf8(data)
                        .map(Rc::from)
                        .map_err(|_| "invalid text returned by hosted standard library".into())
                },
            )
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
    use std::sync::Mutex;

    #[repr(C)]
    #[derive(Default)]
    struct Timespec {
        seconds: i64,
        nanos: i64,
    }

    unsafe extern "C" {
        fn clock_gettime(clock: c_int, value: *mut Timespec) -> c_int;
        fn clock_nanosleep(
            clock: c_int,
            flags: c_int,
            request: *const Timespec,
            remaining: *mut Timespec,
        ) -> c_int;
    }

    pub(super) fn clock_gettime_call(clock: i32) -> [i64; 3] {
        let mut value = Timespec::default();
        // SAFETY: The output points to initialized, writable x86-64 Linux timespec storage.
        let status = unsafe { clock_gettime(clock, &mut value) };
        [i64::from(status), value.seconds, value.nanos]
    }

    pub(super) fn clock_nanosleep_call(seconds: i64, nanos: i64) -> [i64; 3] {
        let request = Timespec { seconds, nanos };
        let mut remaining = Timespec::default();
        // SAFETY: Both timespecs live for the call and the output is separate and writable.
        let status = unsafe { clock_nanosleep(1, 0, &request, &mut remaining) };
        [i64::from(status), remaining.seconds, remaining.nanos]
    }

    type Binding = unsafe extern "C" fn(*const c_char, usize, *mut usize) -> *const c_char;

    unsafe extern "C" {
        static mut __vita_host_argc: c_int;
        static mut __vita_host_argv: *const *const c_char;
        fn __vita_host_release();
        fn __vita_sync_create() -> usize;
        fn __vita_sync_swap(registry: usize) -> usize;
        fn __vita_sync_destroy(registry: usize);
        fn __vita_sync_dispatch(
            code: i64,
            handle: i64,
            argument: i64,
            third: i64,
            count: i64,
            index: i64,
            next_head: i64,
            next_count: i64,
            out: usize,
        );
        fn __vita_net_swap(registry: *mut c_void) -> *mut c_void;
        fn __vita_net_cleanup(registry: *mut c_void);
        fn __vita_file_swap(registry: *mut c_void) -> *mut c_void;
        fn __vita_file_cleanup(registry: *mut c_void);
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
        __vita_std_try_replace,
        __vita_std_file_try_read,
        __vita_std_file_read_bytes,
        __vita_std_file_read_bytes_raw,
        __vita_std_file_sync,
        __vita_std_file_sync_dir,
        __vita_std_file_append,
        __vita_std_file_list_dir,
        __vita_std_file_open,
        __vita_std_file_handle_read,
        __vita_std_file_handle_read_raw,
        __vita_std_file_handle_write,
        __vita_std_file_handle_seek,
        __vita_std_file_handle_sync,
        __vita_std_file_handle_close,
        __vita_std_temp_dir,
        __vita_std_which,
        __vita_std_env_lookup,
        __vita_std_env_has,
        __vita_std_env_set,
        __vita_std_env_unset,
        __vita_std_random_secure,
        __vita_std_net_resolve,
        __vita_std_net_tcp_connect,
        __vita_std_net_tcp_listen,
        __vita_std_net_udp_bind,
        __vita_std_net_tcp_accept,
        __vita_std_net_tcp_try_accept,
        __vita_std_net_local_port,
        __vita_std_net_tcp_send,
        __vita_std_net_tcp_try_send,
        __vita_std_net_udp_send,
        __vita_std_net_tcp_recv,
        __vita_std_net_tcp_try_recv,
        __vita_std_net_udp_recv,
        __vita_std_net_poll_many,
        __vita_std_net_poll_ready,
        __vita_std_net_close,
    );

    pub(super) struct SyncRegistry(usize);

    impl SyncRegistry {
        pub(super) fn new() -> Self {
            Self(unsafe { __vita_sync_create() })
        }

        pub(super) fn address(&self) -> usize {
            self.0
        }

        pub(super) fn dispatch(&self, args: [i64; 8]) -> [i64; 4] {
            let [
                code,
                handle,
                argument,
                third,
                count,
                index,
                next_head,
                next_count,
            ] = args;
            let mut out = [0; 4];
            // SAFETY: The caller owns four output slots and the registry
            // outlives this call. Installation is local to the calling thread.
            unsafe {
                let previous = __vita_sync_swap(self.0);
                __vita_sync_dispatch(
                    code,
                    handle,
                    argument,
                    third,
                    count,
                    index,
                    next_head,
                    next_count,
                    out.as_mut_ptr().expose_provenance(),
                );
                __vita_sync_swap(previous);
            }
            out
        }
    }

    impl Drop for SyncRegistry {
        fn drop(&mut self) {
            unsafe { __vita_sync_destroy(self.0) }
        }
    }

    #[derive(Default)]
    pub(super) struct SocketRegistry(*mut c_void);

    // SAFETY: An owned socket registry has no thread affinity. The host binding
    // lock covers each call that installs the registry in the runtime.
    unsafe impl Send for SocketRegistry {}

    impl Drop for SocketRegistry {
        fn drop(&mut self) {
            // SAFETY: No callback can access the registry once its owner drops.
            unsafe { __vita_net_cleanup(self.0) };
        }
    }

    #[derive(Default)]
    pub(super) struct FileRegistry(*mut c_void);

    // SAFETY: Descriptor ownership is independent of the calling thread.
    // The host binding lock covers each call that installs this registry.
    unsafe impl Send for FileRegistry {}

    impl Drop for FileRegistry {
        fn drop(&mut self) {
            // SAFETY: No callback can access the registry once its owner drops.
            unsafe { __vita_file_cleanup(self.0) };
        }
    }

    // Serialize access to process state and installed resource registries.
    // Worker synchronization uses its own registry.
    static LOCK: Mutex<()> = Mutex::new(());

    pub(super) fn reply<T>(
        symbol: &str,
        input: &str,
        args: &[CString],
        sockets: &Mutex<SocketRegistry>,
        files: &Mutex<FileRegistry>,
        decode: impl FnOnce(&[u8]) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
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
        let mut file_registry =
            if symbol == "__vita_std_file_open" || symbol.starts_with("__vita_std_file_handle_") {
                Some(files.lock().map_err(|_| "file registry lock poisoned")?)
            } else {
                None
            };
        let mut length = 0;
        // SAFETY: The lock covers the runtime globals, the input and argv live for
        // the call, and we copy the runtime reply before releasing its storage.
        unsafe {
            if let Some(argv) = &argv {
                __vita_host_argc = args.len() as c_int;
                __vita_host_argv = argv.as_ptr();
            }
            let previous_registry = registry.as_mut().map(|owner| __vita_net_swap(owner.0));
            let previous_files = file_registry
                .as_mut()
                .map(|owner| __vita_file_swap(owner.0));
            let pointer = call(input.as_ptr().cast(), input.len(), &mut length);
            if let Some((owner, previous)) = file_registry.as_mut().zip(previous_files) {
                owner.0 = __vita_file_swap(previous);
            }
            if let Some((owner, previous)) = registry.as_mut().zip(previous_registry) {
                owner.0 = __vita_net_swap(previous);
            }
            let result = decode(std::slice::from_raw_parts(pointer.cast(), length));
            __vita_host_release();
            if argv.is_some() {
                __vita_host_argc = 0;
                __vita_host_argv = std::ptr::null();
            }
            result.map(Some)
        }
    }
}
