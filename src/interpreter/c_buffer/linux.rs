use super::{CellMap, Scalar, Value};
use crate::ir::is_c_buffer_name;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

pub(super) struct Library(NonNull<c_void>);

impl Library {
    pub(super) unsafe fn open(path: &Path) -> Result<Self, String> {
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let name = CString::new(canonical.as_os_str().as_bytes())
            .map_err(|_| format!("C library path contains a null byte: {}", path.display()))?;
        const RTLD_NOW: c_int = 2;
        // SAFETY: The caller has opted into running this library's native code.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        NonNull::new(handle)
            .map(Self)
            .ok_or_else(|| format!("{}: {}", path.display(), loader_error()))
    }

    fn resolve(&self, symbol: &str) -> Result<NonNull<c_void>, String> {
        let c_symbol = CString::new(symbol).expect("validated C adapter symbol");
        // SAFETY: The library is live and the name is a C string.
        let address = unsafe {
            dlerror();
            dlsym(self.0.as_ptr(), c_symbol.as_ptr())
        };
        NonNull::new(address).ok_or_else(|| format!("cannot resolve {symbol}: {}", loader_error()))
    }

    pub(super) fn text(&self, symbol: &str, input: &str) -> Result<Option<Rc<str>>, String> {
        if !symbol
            .strip_prefix("vita_text_")
            .is_some_and(is_c_buffer_name)
        {
            return Err(format!("invalid C text symbol {symbol}"));
        }
        let address = self.resolve(symbol)?;
        // SAFETY: The library contract guarantees the text ABI for this symbol.
        let call: unsafe extern "C" fn(*const u8, usize, *mut usize) -> *const u8 =
            unsafe { std::mem::transmute(address.as_ptr()) };
        let mut len = usize::MAX;
        // SAFETY: The input is readable until after the result is copied.
        let data = unsafe { call(input.as_ptr(), input.len(), &mut len) };
        if data.is_null() || len > isize::MAX as usize - 8 {
            return Ok(None);
        }
        // SAFETY: A correctly implemented adapter returns a readable buffer of len bytes.
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        Ok(std::str::from_utf8(bytes).ok().map(Rc::from))
    }

    pub(super) fn changes(
        &self,
        map: &CellMap,
        symbol: &str,
        element: Scalar,
        writable: bool,
    ) -> Result<Vec<(usize, Value)>, String> {
        let scalar_name = element.to_string();
        let prefix = format!("vita_buffer_{scalar_name}_");
        let valid = symbol.strip_prefix(&prefix).is_some_and(is_c_buffer_name);
        if !valid {
            return Err(format!("invalid C buffer symbol {symbol}"));
        }
        let address = self.resolve(symbol)?;

        if !matches!(
            element,
            Scalar::Integer {
                bits: 32 | 64 | 128,
                ..
            } | Scalar::Usize
                | Scalar::Float(32 | 64 | 128)
        ) {
            return Err(format!("unsupported C buffer scalar {element}"));
        }
        let mut ctx = BufferContext {
            map,
            element,
            changes: Vec::new(),
        };
        unsafe extern "C" {
            fn __vita_interp_call_buffer(
                callback: *mut c_void,
                context: *mut c_void,
                width: usize,
                writable: i32,
            );
        }
        // The runtime owns scratch storage. The foreign callback sees only
        // that storage, while our context stays live until writeback finishes.
        unsafe {
            __vita_interp_call_buffer(
                address.as_ptr(),
                std::ptr::from_mut(&mut ctx).cast(),
                (element.bits() / 8) as usize,
                i32::from(writable),
            );
        }
        Ok(ctx.changes)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: This handle was obtained from dlopen and is closed exactly once.
        unsafe { dlclose(self.0.as_ptr()) };
    }
}

fn loader_error() -> String {
    // SAFETY: dlerror's thread-local string can be copied before the next loader call.
    unsafe {
        let message = dlerror();
        if message.is_null() {
            "dynamic loader returned a null address".into()
        } else {
            CStr::from_ptr(message).to_string_lossy().into_owned()
        }
    }
}

struct BufferContext<'a> {
    map: &'a CellMap,
    element: Scalar,
    changes: Vec<(usize, Value)>,
}

// Only the trusted FFI runtime calls these adapters, synchronously, with an
// index below the length of the context supplied by Library::changes.
#[unsafe(no_mangle)]
unsafe extern "C" fn __vita_interp_buffer_length(ctx: *const BufferContext<'_>) -> usize {
    unsafe { &*ctx }.map.borrow().len()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __vita_interp_buffer_value(
    ctx: *const BufferContext<'_>,
    index: usize,
) -> i128 {
    let ctx = unsafe { &*ctx };
    let map = ctx.map.borrow();
    let Value::Cell(cell, _) = &map[index] else {
        unreachable!("checked scalar array")
    };
    match *cell.borrow() {
        Value::Integer(n) | Value::F128(n) => n,
        Value::F32(x) => i128::from(x.to_bits()),
        Value::F64(x) => i128::from(x.to_bits()),
        _ => unreachable!("checked buffer element"),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __vita_interp_buffer_change(
    ctx: *mut BufferContext<'_>,
    index: usize,
    bits: i128,
) {
    let ctx = unsafe { &mut *ctx };
    let value = match ctx.element {
        Scalar::Integer {
            signed: true,
            bits: 32,
        } => Value::Integer(i128::from(bits as i32)),
        Scalar::Integer {
            signed: true,
            bits: 64,
        } => Value::Integer(i128::from(bits as i64)),
        Scalar::Integer { .. } | Scalar::Usize => Value::Integer(bits),
        Scalar::Float(32) => Value::F32(f32::from_bits(bits as u32)),
        Scalar::Float(64) => Value::F64(f64::from_bits(bits as u64)),
        Scalar::Float(128) => Value::F128(bits),
        _ => unreachable!("checked buffer element"),
    };
    ctx.changes.push((index, value));
}
