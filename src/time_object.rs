// Argument normalization for Time construction.

use crate::{
    array_packer::{nat_rust_pack_argument_error, pack_argument_error},
    byte_buffer::Bytes,
    kernel_module::kernel_integer,
    read_outcome, responds_to, send_operation, send_with_arguments, send_without_arguments,
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_void, CStr};

extern "C" {
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_value_is_string(value: Value) -> bool;
    fn nat_rust_value_is_integer(value: Value) -> bool;
    fn nat_rust_time_exact_number_error(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

const HOUR: i64 = 3600;
const MINUTE: i64 = 60;
const DAY: i64 = 24 * HOUR;

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) }
}

fn byte_at(bytes: *const u8, length: usize, index: usize) -> u8 {
    if index < length { unsafe { bytes.wrapping_add(index).read() } } else { 0 }
}

fn two_digits(bytes: *const u8, length: usize, index: usize) -> Option<i64> {
    let high = byte_at(bytes, length, index);
    let low = byte_at(bytes, length, index.wrapping_add(1));
    if !high.is_ascii_digit() || !low.is_ascii_digit() {
        return None;
    }
    Some((high.wrapping_sub(b'0') as i64).wrapping_mul(10).wrapping_add(low.wrapping_sub(b'0') as i64))
}

// Parses "UTC", a military zone letter, or "+HH:MM" with optional ":SS".
fn parse_offset(bytes: *const u8, length: usize) -> Option<Result<i64, ()>> {
    if length == 3 && byte_at(bytes, length, 0) == b'U' && byte_at(bytes, length, 1) == b'T' && byte_at(bytes, length, 2) == b'C' {
        return Some(Ok(0));
    }
    if length == 1 {
        let letter = byte_at(bytes, length, 0) as i64;
        let hours = match letter as u8 {
            b'A'..=b'I' => letter.wrapping_sub(b'A' as i64).wrapping_add(1),
            b'K'..=b'M' => letter.wrapping_sub(b'K' as i64).wrapping_add(10),
            b'N'..=b'Y' => letter.wrapping_sub(b'N' as i64).wrapping_add(1).wrapping_neg(),
            b'Z' => 0,
            _ => return None,
        };
        return Some(Ok(hours.wrapping_mul(HOUR)));
    }
    if length != 6 && length != 9 {
        return None;
    }
    let sign = match byte_at(bytes, length, 0) {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours = two_digits(bytes, length, 1)?;
    if byte_at(bytes, length, 3) != b':' {
        return None;
    }
    let minutes = two_digits(bytes, length, 4)?;
    let seconds = if length == 9 {
        if byte_at(bytes, length, 6) != b':' {
            return None;
        }
        two_digits(bytes, length, 7)?
    } else {
        0
    };
    if hours >= 24 || minutes >= 60 || seconds >= 60 {
        return Some(Err(()));
    }
    let total = hours.wrapping_mul(HOUR).wrapping_add(minutes.wrapping_mul(MINUTE)).wrapping_add(seconds);
    Some(Ok(if sign < 0 { total.wrapping_neg() } else { total }))
}

fn offset_range_error(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<i64> {
    pack_argument_error(env, b"utc_offset out of range", native_exception).map(|_| 0)
}

// Keep these modes in sync with time_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)] // The native caller selects the conversion.
pub(crate) enum ZoneConversion {
    None,
    UtcToLocal,
    LocalToUtc,
}

fn epoch_seconds(env: *mut c_void, time: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let seconds = send_without_arguments(env, time, c"to_i", native_exception)?;
    coerce_value(env, seconds, ValueConversion::Integer, native_exception)
}

// Days from 1970-01-01 to the given proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year.wrapping_sub(1) } else { year };
    let era = if year >= 0 {
        (year as u64 / 400) as i64
    } else {
        (((year.wrapping_neg() as u64).wrapping_add(399) / 400) as i64).wrapping_neg()
    };
    let year_of_era = year.wrapping_sub(era.wrapping_mul(400)) as u64;
    let month_index = if month > 2 { month.wrapping_sub(3) } else { month.wrapping_add(9) } as u64;
    let day_of_year = (153u64.wrapping_mul(month_index).wrapping_add(2) / 5) as i64;
    let day_of_year = day_of_year.wrapping_add(day).wrapping_sub(1);
    let day_of_era = (year_of_era.wrapping_mul(365).wrapping_add(year_of_era / 4).wrapping_sub(year_of_era / 100)) as i64;
    era.wrapping_mul(146_097).wrapping_add(day_of_era).wrapping_add(day_of_year).wrapping_sub(719_468)
}

// The seconds since the epoch of a time's wall clock fields read as UTC.
// An Integer is already a count of seconds, and an object without date
// fields is read with to_i.
fn wall_clock_seconds(env: *mut c_void, time: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let integer = time.as_fixnum().is_some() || unsafe { nat_rust_value_is_integer(time) };
    if integer || !responds_to(env, time, c"year", native_exception)? {
        return epoch_seconds(env, time, native_exception);
    }
    let field = |name: &CStr| -> RubyResult<i64> {
        let value = send_without_arguments(env, time, name, native_exception)?;
        fixnum_field(env, value, native_exception)
    };
    let days = days_from_civil(field(c"year")?, field(c"mon")?, field(c"mday")?);
    let seconds = days
        .wrapping_mul(DAY)
        .wrapping_add(field(c"hour")?.wrapping_mul(HOUR))
        .wrapping_add(field(c"min")?.wrapping_mul(MINUTE))
        .wrapping_add(field(c"sec")?);
    Ok(Value::from_fixnum(seconds))
}

fn normalize_timezone(
    env: *mut c_void, mut value: Value, conversion: ZoneConversion, time: Value, native_exception: *mut c_void,
) -> RubyResult<i64> {
    if unsafe { nat_rust_value_is_string(value) } || responds_to(env, value, c"to_str", native_exception)? {
        let string = coerce_value(env, value, ValueConversion::String, native_exception)?;
        let (bytes, length) = string_bytes(string);
        return match parse_offset(bytes, length) {
            Some(Ok(offset)) => Ok(offset),
            Some(Err(())) => offset_range_error(env, native_exception),
            None => {
                let mut message = Bytes::new();
                message.extend(b"\"+HH:MM\", \"-HH:MM\", \"UTC\" or \"A\"..\"I\",\"K\"..\"Z\" expected for utc_offset: ");
                let mut index = 0;
                while index < length {
                    message.push(byte_at(bytes, length, index));
                    index = index.wrapping_add(1);
                }
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_pack_argument_error(env, message.data.cast(), message.length, native_exception, &mut detail)
                };
                read_outcome(status, detail).map(|_| 0)
            }
        };
    }
    let method = match conversion {
        ZoneConversion::UtcToLocal => Some(c"utc_to_local"),
        ZoneConversion::LocalToUtc => Some(c"local_to_utc"),
        ZoneConversion::None => None,
    };
    // A timezone object converts the time, and the offset is the difference
    // between the two times in seconds, as in MRI.
    if let Some(method) = method {
        if responds_to(env, value, method, native_exception)? {
            let converted = send_with_arguments(env, value, method, &[time], native_exception)?;
            let converted = if conversion == ZoneConversion::UtcToLocal {
                wall_clock_seconds(env, converted, native_exception)?
            } else {
                epoch_seconds(env, converted, native_exception)?
            };
            let original = epoch_seconds(env, time, native_exception)?;
            value = if conversion == ZoneConversion::LocalToUtc {
                send_operation(env, original, c"-", converted, native_exception)?
            } else {
                send_operation(env, converted, c"-", original, native_exception)?
            };
        }
    }
    if value.as_fixnum().is_some()
        || unsafe { nat_rust_value_is_integer(value) }
        || responds_to(env, value, c"to_int", native_exception)?
    {
        let seconds = coerce_value(env, value, ValueConversion::Integer, native_exception)?.as_fixnum();
        return match seconds {
            Some(seconds) if seconds > -DAY && seconds < DAY => Ok(seconds),
            _ => offset_range_error(env, native_exception),
        };
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_time_exact_number_error(env, value, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| 0)
}

fn fixnum_field(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, native_exception)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => pack_argument_error(env, b"argument out of range", native_exception).map(|_| 0),
    }
}

fn normalize_field(env: *mut c_void, mut value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = value.as_fixnum().is_some() || unsafe { nat_rust_value_is_integer(value) };
    if !integer && responds_to(env, value, c"to_i", native_exception)? {
        value = send_without_arguments(env, value, c"to_i", native_exception)?;
    }
    fixnum_field(env, value, native_exception)
}

const MONTHS: [&[u8; 3]; 12] = [b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec"];

fn month_out_of_range(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<i64> {
    pack_argument_error(env, b"mon out of range", native_exception).map(|_| 0)
}

fn normalize_month(env: *mut c_void, mut value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    if value.is_nil() {
        return Ok(0);
    }
    let integer = value.as_fixnum().is_some() || unsafe { nat_rust_value_is_integer(value) };
    if !integer {
        if unsafe { nat_rust_value_is_string(value) } || responds_to(env, value, c"to_str", native_exception)? {
            let string = coerce_value(env, value, ValueConversion::String, native_exception)?;
            let (bytes, length) = string_bytes(string);
            if length == 3 {
                let mut month: usize = 0;
                while let Some(name) = MONTHS.get(month) {
                    let same = byte_at(bytes, length, 0).to_ascii_lowercase() == name[0]
                        && byte_at(bytes, length, 1).to_ascii_lowercase() == name[1]
                        && byte_at(bytes, length, 2).to_ascii_lowercase() == name[2];
                    if same {
                        return Ok(month as i64);
                    }
                    month = month.wrapping_add(1);
                }
            }
            let number = kernel_integer(env, string, Some(Value::from_fixnum(10)), true, native_exception)?;
            return match number.as_fixnum() {
                Some(number) if number >= 1 && number <= 12 => Ok(number.wrapping_sub(1)),
                _ => month_out_of_range(env, native_exception),
            };
        }
        if responds_to(env, value, c"to_int", native_exception)? {
            value = coerce_value(env, value, ValueConversion::Integer, native_exception)?;
        }
    }
    if value.as_fixnum().is_none() && !unsafe { nat_rust_value_is_integer(value) } {
        conversion_error(env, value, c"Integer", ConversionError::Implicit, native_exception)?;
    }
    match value.as_fixnum() {
        Some(number) if number >= 1 && number <= 12 => Ok(number.wrapping_sub(1)),
        _ => month_out_of_range(env, native_exception),
    }
}

// Keep these field kinds in sync with time_object.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native caller selects the field.
pub(crate) enum TimeField {
    Plain,
    Bounded,
    Month,
    Timezone,
}

/// # Safety
///
/// The environment and value are live. `result`, `native_exception`, and
/// `payload` are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_normalize_time_field(
    env: *mut c_void, field: TimeField, value: Value, minimum: i64, maximum: i64, conversion: ZoneConversion,
    time: Value, result: *mut i64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = match field {
        TimeField::Plain => normalize_field(env, value, native_exception),
        TimeField::Bounded if value.is_nil() => Ok(minimum),
        TimeField::Bounded => normalize_field(env, value, native_exception).and_then(|number| {
            if number < minimum || number > maximum {
                pack_argument_error(env, b"argument out of range", native_exception).map(|_| 0)
            } else {
                Ok(number)
            }
        }),
        TimeField::Month => normalize_month(env, value, native_exception),
        TimeField::Timezone => normalize_timezone(env, value, conversion, time, native_exception),
    };
    match outcome {
        Ok(number) => {
            unsafe { result.write(number) };
            Status::Ok
        }
        Err(error) => unsafe { crate::write_value_outcome(Err(error), payload) },
    }
}
