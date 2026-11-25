use crate::{nat_rust_string_create, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::null_mut;

extern "C" {
    fn dtoa_r(
        value: f64, mode: c_int, ndigits: c_int, decimal_point: *mut c_int, sign: *mut c_int,
        end: *mut *mut c_char, buffer: *mut c_char, length: usize,
    ) -> *mut c_char;
    fn abort() -> !;
}

// Keep the ABI tags in sync with float_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum FloatFormat {
    Display,
    Marshal,
}

struct FloatText {
    // A binary64 value has at most 17 significant decimal digits. Leave room
    // for a sign, decimal point, exponent or leading zeroes, and a terminal NUL.
    bytes: [u8; 32],
    len: usize,
}

impl FloatText {
    fn new() -> Self {
        Self { bytes: [0; 32], len: 0 }
    }

    fn push(&mut self, byte: u8) {
        let Some(destination) = self.bytes.get_mut(self.len) else { unsafe { abort() } };
        *destination = byte;
        self.len = self.len.wrapping_add(1);
    }

    fn append_digits(&mut self, digits: &[u8; 32], mut start: usize, end: usize) {
        while start < end {
            let Some(&byte) = digits.get(start) else { unsafe { abort() } };
            self.push(byte);
            start = start.wrapping_add(1);
        }
    }

    fn push_exponent(&mut self, exponent: i32, display: bool) {
        self.push(b'e');
        if exponent < 0 {
            self.push(b'-');
        } else if display {
            self.push(b'+');
        }

        let magnitude = exponent.unsigned_abs();
        if magnitude >= 100 {
            self.push(b'0'.wrapping_add((magnitude / 100) as u8));
        }
        if display || magnitude >= 10 {
            self.push(b'0'.wrapping_add((magnitude / 10 % 10) as u8));
        }
        self.push(b'0'.wrapping_add((magnitude % 10) as u8));
    }
}

fn finite_float_text(value: f64, format: FloatFormat) -> FloatText {
    let mut buffer = [0u8; 32];
    let mut decimal_point = 0;
    let mut sign = 0;
    let mut end = null_mut();
    // Mode 0 produces the shortest correctly rounded spelling in caller-owned storage.
    let digits = unsafe {
        dtoa_r(value, 0, 0, &mut decimal_point, &mut sign, &mut end, buffer.as_mut_ptr().cast(), buffer.len())
    };
    let len = (end as usize).wrapping_sub(digits as usize);
    if digits.is_null() || len == 0 || len >= buffer.len() {
        unsafe { abort() };
    }

    let mut text = FloatText::new();
    if sign != 0 {
        text.push(b'-');
    }

    let display = matches!(format, FloatFormat::Display);
    let digit_count = len as i32;
    let exponential = decimal_point <= -4 || if display {
        decimal_point >= digit_count && decimal_point > f64::DIGITS as i32
    } else {
        decimal_point > digit_count
    };
    if exponential {
        text.push(buffer[0]);
        if len > 1 {
            text.push(b'.');
            text.append_digits(&buffer, 1, len);
        } else if display {
            text.push(b'.');
            text.push(b'0');
        }
        text.push_exponent(decimal_point.wrapping_sub(1), display);
    } else if decimal_point <= 0 {
        text.push(b'0');
        text.push(b'.');
        let mut zeros = decimal_point.unsigned_abs();
        while zeros != 0 {
            text.push(b'0');
            zeros = zeros.wrapping_sub(1);
        }
        text.append_digits(&buffer, 0, len);
    } else if decimal_point < digit_count {
        let split = decimal_point as usize;
        text.append_digits(&buffer, 0, split);
        text.push(b'.');
        text.append_digits(&buffer, split, len);
    } else {
        text.append_digits(&buffer, 0, len);
        let mut position = digit_count;
        while position < decimal_point {
            text.push(b'0');
            position = position.wrapping_add(1);
        }
        if display {
            text.push(b'.');
            text.push(b'0');
        }
    }

    text.push(0);
    text
}

fn special_float_text(value: f64, format: FloatFormat) -> Option<&'static CStr> {
    match format {
        FloatFormat::Display if value.is_nan() => Some(c"NaN"),
        FloatFormat::Display if value == f64::INFINITY => Some(c"Infinity"),
        FloatFormat::Display if value == f64::NEG_INFINITY => Some(c"-Infinity"),
        FloatFormat::Marshal if value.is_nan() => Some(c"nan"),
        FloatFormat::Marshal if value == f64::INFINITY => Some(c"inf"),
        FloatFormat::Marshal if value == f64::NEG_INFINITY => Some(c"-inf"),
        FloatFormat::Marshal if value == 0.0 => Some(if value.is_sign_negative() { c"-0" } else { c"0" }),
        _ => None,
    }
}

fn format_float(value: f64, format: FloatFormat, native_exception: *mut c_void) -> RubyResult<Value> {
    let finite;
    let bytes = if let Some(text) = special_float_text(value, format) {
        text.as_ptr()
    } else {
        finite = finite_float_text(value, format);
        finite.bytes.as_ptr().cast()
    };
    let mut detail = 0;
    let status = unsafe { nat_rust_string_create(bytes, true, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The format tag must be valid and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_format_float(
    value: f64, format: FloatFormat, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(format_float(value, format, native_exception), payload) }
}
