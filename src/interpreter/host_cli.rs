//! Process-wide host services are available only to the explicit CLI run path.
use std::rc::Rc;

pub(crate) struct Host {
    #[cfg(vita_host_stdlib)]
    args: Vec<std::ffi::CString>,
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
            Ok(Self { args })
        }
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (source, args);
            Ok(Self {})
        }
    }

    pub(super) fn text(&self, symbol: &str, input: &str) -> Result<Option<Rc<str>>, String> {
        #[cfg(vita_host_stdlib)]
        return platform::text(symbol, input, &self.args);
        #[cfg(not(vita_host_stdlib))]
        {
            let _ = (symbol, input);
            Ok(None)
        }
    }
}

#[cfg(vita_host_stdlib)]
mod platform {
    use std::ffi::{CString, c_char, c_int};
    use std::rc::Rc;
    use std::sync::Mutex;

    type Binding = unsafe extern "C" fn(*const c_char, usize, *mut usize) -> *const c_char;

    unsafe extern "C" {
        static mut __vita_host_argc: c_int;
        static mut __vita_host_argv: *const *const c_char;
        fn __vita_host_release();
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
    );

    // The C argument globals and one-result scratch allocation are shared by
    // all hosted calls, including calls made by different interpreter sessions.
    static LOCK: Mutex<()> = Mutex::new(());

    pub(super) fn text(
        symbol: &str,
        input: &str,
        args: &[CString],
    ) -> Result<Option<Rc<str>>, String> {
        let Some(call) = binding(symbol) else {
            return Ok(None);
        };
        let mut argv: Vec<_> = args.iter().map(|arg| arg.as_ptr()).collect();
        argv.push(std::ptr::null());
        let _guard = LOCK
            .lock()
            .map_err(|_| "hosted standard library lock poisoned")?;
        let mut length = 0;
        // SAFETY: The lock covers the C globals, the input and argv live for
        // the call, and we copy the trusted C result before releasing it.
        unsafe {
            __vita_host_argc = args.len() as c_int;
            __vita_host_argv = argv.as_ptr();
            let pointer = call(input.as_ptr().cast(), input.len(), &mut length);
            let result = std::str::from_utf8(std::slice::from_raw_parts(pointer.cast(), length))
                .map(Rc::from)
                .map_err(|_| "invalid text returned by hosted standard library".into());
            __vita_host_release();
            __vita_host_argc = 0;
            __vita_host_argv = std::ptr::null();
            result.map(Some)
        }
    }
}
