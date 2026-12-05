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

        macro_rules! marshal {
            ($extract:expr, $bits:expr, $wrap:expr) => {{
                // SAFETY: The library contract matches the validated scalar-specific
                // symbol to the ABI for the scratch elements below.
                unsafe { marshal(map, address, writable, $extract, $bits, $wrap) }
            }};
        }
        macro_rules! integer {
            ($type:ty) => {
                marshal!(
                    |value: &Value| value.integer() as $type,
                    |value| value,
                    |value| Value::Integer(value as i128)
                )
            };
        }
        let changes = match element {
            Scalar::Integer {
                bits: 32,
                signed: true,
            } => integer!(i32),
            Scalar::Integer {
                bits: 32,
                signed: false,
            } => integer!(u32),
            Scalar::Integer {
                bits: 64,
                signed: true,
            } => integer!(i64),
            Scalar::Integer {
                bits: 64,
                signed: false,
            } => integer!(u64),
            Scalar::Integer {
                bits: 128,
                signed: true,
            } => integer!(i128),
            Scalar::Usize => integer!(usize),
            Scalar::Float(32) => marshal!(
                |value: &Value| match value {
                    Value::F32(value) => *value,
                    _ => unreachable!("checked f32 buffer element"),
                },
                f32::to_bits,
                Value::F32
            ),
            Scalar::Float(64) => marshal!(
                |value: &Value| match value {
                    Value::F64(value) => *value,
                    _ => unreachable!("checked f64 buffer element"),
                },
                f64::to_bits,
                Value::F64
            ),
            // The C ABI passes binary128 by pointer. i128 has the same size and alignment
            // on this host and holds its bits without any float conversion.
            Scalar::Float(128) => marshal!(
                |value: &Value| match value {
                    Value::F128(bits) => *bits,
                    _ => unreachable!("checked f128 buffer element"),
                },
                |bits| bits,
                Value::F128
            ),
            _ => return Err(format!("unsupported C buffer scalar {element}")),
        };
        Ok(changes)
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

unsafe fn marshal<T: Copy, Bits: Eq>(
    map: &CellMap,
    address: NonNull<c_void>,
    writable: bool,
    extract: impl Fn(&Value) -> T,
    bits: impl Fn(T) -> Bits,
    wrap: impl Fn(T) -> Value,
) -> Vec<(usize, Value)> {
    let mut scratch: Vec<T> = map
        .borrow()
        .iter()
        .map(|entry| match entry {
            Value::Cell(cell, _) => extract(&cell.borrow()),
            _ => unreachable!("checked C buffer element"),
        })
        .collect();

    if !writable {
        // SAFETY: The validated symbol has this ABI, and scratch is scoped to the call.
        unsafe {
            let read: unsafe extern "C" fn(*const T, usize) = std::mem::transmute(address.as_ptr());
            read(scratch.as_ptr(), scratch.len());
        }
        return Vec::new();
    }

    let original: Vec<Bits> = scratch.iter().copied().map(&bits).collect();
    // SAFETY: The validated symbol has this ABI, and scratch is scoped to the call.
    unsafe {
        let write: unsafe extern "C" fn(*mut T, usize) = std::mem::transmute(address.as_ptr());
        write(scratch.as_mut_ptr(), scratch.len());
    }
    scratch
        .into_iter()
        .zip(original)
        .enumerate()
        .filter(|(_, (value, original_bits))| bits(*value) != *original_bits)
        .map(|(index, (value, _))| (index, wrap(value)))
        .collect()
}
