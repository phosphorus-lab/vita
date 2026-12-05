//! IEEE binary128 on Vita's hosted x86_64 GNU/Linux target.
use crate::ir::Binary;

#[cfg(vita_host_quad)]
mod host {
    use std::ffi::{CString, c_char, c_int, c_uint};

    #[repr(C)]
    #[derive(Default)]
    struct Bits {
        low: u64,
        high: u64,
    }

    impl From<i128> for Bits {
        fn from(bits: i128) -> Self {
            Self {
                low: bits as u64,
                high: (bits >> 64) as u64,
            }
        }
    }

    impl From<Bits> for i128 {
        fn from(bits: Bits) -> Self {
            ((bits.high as i128) << 64) | i128::from(bits.low)
        }
    }

    unsafe extern "C" {
        fn vita_quad_parse(text: *const c_char, out: *mut Bits) -> c_int;
        fn vita_quad_binary(op: c_uint, left: *const Bits, right: *const Bits, out: *mut Bits);
        fn vita_quad_cmp(left: *const Bits, right: *const Bits) -> c_int;
        fn vita_quad_sqrt(value: *const Bits, out: *mut Bits);
        fn vita_quad_format(out: *mut c_char, capacity: usize, bits: *const Bits) -> c_int;
    }

    pub fn parse(text: &str) -> Option<i128> {
        let text = CString::new(text).ok()?;
        let mut bits = Bits::default();
        // SAFETY: The string and writable binary128 output outlive the call.
        (unsafe { vita_quad_parse(text.as_ptr(), &mut bits) } != 0).then(|| bits.into())
    }

    pub fn calculate(op: u32, left: i128, right: i128) -> i128 {
        let mut bits = Bits::default();
        // SAFETY: The pointers provide the declared binary128 representations.
        unsafe { vita_quad_binary(op, &left.into(), &right.into(), &mut bits) };
        bits.into()
    }

    pub fn cmp(left: i128, right: i128) -> i32 {
        // SAFETY: The binary128 inputs remain live through the comparison.
        unsafe { vita_quad_cmp(&left.into(), &right.into()) }
    }

    pub fn sqrt(value: i128) -> i128 {
        let mut bits = Bits::default();
        // SAFETY: The pointers provide the declared binary128 representations.
        unsafe { vita_quad_sqrt(&value.into(), &mut bits) };
        bits.into()
    }

    pub fn format(bits: i128) -> String {
        if super::is_nan(bits) {
            return "nan".into();
        }
        let mut text = [0u8; 64];
        // SAFETY: The supplied capacity matches the writable output buffer.
        let len = unsafe { vita_quad_format(text.as_mut_ptr().cast(), text.len(), &bits.into()) };
        assert!((0..text.len() as i32).contains(&len));
        std::str::from_utf8(&text[..len as usize])
            .expect("decimal binary128")
            .into()
    }
}

#[cfg(not(vita_host_quad))]
mod host {
    pub fn parse(_: &str) -> Option<i128> {
        None
    }
    pub fn calculate(_: u32, _: i128, _: i128) -> i128 {
        unreachable!("binary128 requires the hosted x86_64 GNU/Linux target")
    }
    pub fn cmp(_: i128, _: i128) -> i32 {
        unreachable!("binary128 requires the hosted x86_64 GNU/Linux target")
    }
    pub fn sqrt(_: i128) -> i128 {
        unreachable!("binary128 requires the hosted x86_64 GNU/Linux target")
    }
    pub fn format(_: i128) -> String {
        unreachable!("binary128 requires the hosted x86_64 GNU/Linux target")
    }
}
pub(crate) use host::{format, parse, sqrt};

const EXPONENT: i128 = 0x7fff_i128 << 112;
const FRACTION: i128 = (1_i128 << 112) - 1;

pub(crate) fn is_nan(bits: i128) -> bool {
    !is_finite(bits) && (bits & FRACTION != 0)
}

pub(crate) fn is_finite(bits: i128) -> bool {
    bits & EXPONENT != EXPONENT
}

pub(crate) fn binary(operation: Binary, left: i128, right: i128) -> i128 {
    let op = match operation {
        Binary::Add => 0,
        Binary::Subtract => 1,
        Binary::Multiply => 2,
        Binary::Divide => 3,
        _ => unreachable!("checked floating arithmetic"),
    };
    host::calculate(op, left, right)
}
pub(crate) fn compare(operation: Binary, left: i128, right: i128) -> bool {
    let ordering = host::cmp(left, right);
    match operation {
        Binary::Equal => ordering == 0,
        Binary::NotEqual => ordering != 0,
        Binary::Less => ordering == -1,
        Binary::Greater => ordering == 1,
        Binary::LessEqual => matches!(ordering, -1 | 0),
        Binary::GreaterEqual => matches!(ordering, 0 | 1),
        _ => unreachable!("checked floating comparison"),
    }
}
