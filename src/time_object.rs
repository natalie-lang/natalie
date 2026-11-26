// Time: construction, argument normalization, arithmetic, and formatting.

use crate::{
    array_packer::{pack_argument_error_status, pack_argument_error},
    byte_buffer::Bytes,
    kernel_module::kernel_integer,
    read_outcome, responds_to, send_operation, send_with_arguments, send_without_arguments,
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    rust_method::{rust_method, Keywords, MethodArgs},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_long, c_void, CStr};

extern "C" {
}

const HOUR: i64 = 3600;
const MINUTE: i64 = 60;
const DAY: i64 = 24 * HOUR;

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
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
#[derive(Clone, Copy, PartialEq)]
enum ZoneConversion {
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
    let integer = time.as_fixnum().is_some() || unsafe { crate::object::is_integer(time) };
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
    if unsafe { crate::object::is_string(value) } || responds_to(env, value, c"to_str", native_exception)? {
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
                    pack_argument_error_status(env, message.data.cast(), message.length, native_exception, &mut detail)
                };
                read_outcome(status, detail).map(|_| 0)
            }
        };
    }
    let method = match conversion {
        ZoneConversion::UtcToLocal => c"utc_to_local",
        ZoneConversion::LocalToUtc => c"local_to_utc",
    };
    // A timezone object converts the time, and the offset is the difference
    // between the two times in seconds, as in MRI.
    {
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
        || unsafe { crate::object::is_integer(value) }
        || responds_to(env, value, c"to_int", native_exception)?
    {
        let seconds = coerce_value(env, value, ValueConversion::Integer, native_exception)?.as_fixnum();
        return match seconds {
            Some(seconds) if seconds > -DAY && seconds < DAY => Ok(seconds),
            _ => offset_range_error(env, native_exception),
        };
    }
    let mut detail = 0;
    let status = unsafe { time_exact_number_error(env, value, native_exception, &mut detail) };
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
    let integer = value.as_fixnum().is_some() || unsafe { crate::object::is_integer(value) };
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
    let integer = value.as_fixnum().is_some() || unsafe { crate::object::is_integer(value) };
    if !integer {
        if unsafe { crate::object::is_string(value) } || responds_to(env, value, c"to_str", native_exception)? {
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
    if value.as_fixnum().is_none() && !unsafe { crate::object::is_integer(value) } {
        conversion_error(env, value, c"Integer", ConversionError::Implicit, native_exception)?;
    }
    match value.as_fixnum() {
        Some(number) if number >= 1 && number <= 12 => Ok(number.wrapping_sub(1)),
        _ => month_out_of_range(env, native_exception),
    }
}

fn bounded_field(env: *mut c_void, value: Value, minimum: i64, maximum: i64, ne: Ne) -> RubyResult<i64> {
    if value.is_nil() {
        return Ok(minimum);
    }
    let number = normalize_field(env, value, ne)?;
    if number < minimum || number > maximum {
        return pack_argument_error(env, b"argument out of range", ne).map(|_| 0);
    }
    Ok(number)
}

type Ne = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Tm {
    sec: c_int,
    min: c_int,
    hour: c_int,
    mday: c_int,
    mon: c_int,
    year: c_int,
    wday: c_int,
    yday: c_int,
    isdst: c_int,
    gmtoff: c_long,
    zone: *const c_char,
}

impl Tm {
    fn zeroed() -> Self {
        Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: core::ptr::null() }
    }
}

const LOCALTIME: i32 = 0;
const UTC: i32 = 1;
const FIXED_OFFSET: i32 = 2;

// Shared with the native TimeObject, which marks the integer and subsec and
// frees the zone. A zero subsec word means no fractional seconds.
#[repr(C)]
struct TimeState {
    integer: Value,
    subsec: Value,
    time: Tm,
    zone: *mut c_char,
    mode: i32,
}

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanoseconds: c_long,
}

extern "C" {
    fn clock_gettime(clock: c_int, time: *mut Timespec) -> c_int;
    fn tzset();
    fn localtime_r(seconds: *const i64, result: *mut Tm) -> *mut Tm;
    fn gmtime_r(seconds: *const i64, result: *mut Tm) -> *mut Tm;
    fn mktime(time: *mut Tm) -> i64;
    fn timegm(time: *mut Tm) -> i64;
    fn strftime(output: *mut c_char, size: usize, format: *const c_char, time: *const Tm) -> usize;
    fn strdup(text: *const c_char) -> *mut c_char;
    fn free(pointer: *mut c_void);
}

fn state_of(time: Value) -> &'static mut TimeState {
    unsafe { &mut *time_state(time) }
}

fn subsec_of(time: Value) -> Option<Value> {
    let subsec = state_of(time).subsec;
    if subsec.to_bits() == 0 { None } else { Some(subsec) }
}

fn set_zone(time: Value, zone: &CStr) {
    let state = state_of(time);
    unsafe { free(state.zone.cast()) };
    state.zone = unsafe { strdup(zone.as_ptr()) };
    state.time.zone = state.zone;
}

fn allocate(class: Value, ne: Ne) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(class.to_bits() as *mut c_void, crate::object::TIME, TIME_SIZE, ne)?;
    Ok(Value::from_bits(cell as u64))
}

fn time_class(env: *mut c_void, ne: Ne) -> RubyResult<Value> {
    crate::top_level_constant(env, c"Time", ne)
}

fn is_time(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<bool> {
    let class = time_class(env, ne)?;
    Ok(send_with_arguments(env, value, c"is_a?", &[class], ne)?.is_truthy())
}

fn local_fields(seconds: i64) -> Tm {
    let mut time = Tm::zeroed();
    unsafe {
        tzset();
        localtime_r(&seconds, &mut time);
    }
    time
}

fn utc_fields(seconds: i64) -> Tm {
    let mut time = Tm::zeroed();
    unsafe { gmtime_r(&seconds, &mut time) };
    time
}

fn rational(env: *mut c_void, numerator: Value, denominator: Value, ne: Ne) -> RubyResult<Value> {
    crate::kernel_module::kernel_rational(env, numerator, Some(denominator), true, ne)
}

fn exact_number_error<T>(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<T> {
    let mut detail = 0;
    let status = unsafe { time_exact_number_error(env, value, ne, &mut detail) };
    read_outcome(status, detail)?;
    unreachable_result()
}

fn unreachable_result<T>() -> RubyResult<T> {
    extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

fn is_integer(value: Value) -> bool {
    value.as_fixnum().is_some() || unsafe { crate::object::is_integer(value) }
}

fn is_zero(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<bool> {
    Ok(send_without_arguments(env, value, c"zero?", ne)?.is_truthy())
}

fn convert_rational(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<Value> {
    if is_integer(value) {
        return rational(env, value, Value::from_fixnum(1), ne);
    }
    if crate::rational_object::rational_parts(value).is_some() {
        return Ok(value);
    }
    let to_int = responds_to(env, value, c"to_int", ne)?;
    if to_int && responds_to(env, value, c"to_r", ne)? {
        return send_without_arguments(env, value, c"to_r", ne);
    }
    if to_int {
        let integer = coerce_value(env, value, ValueConversion::Integer, ne)?;
        return rational(env, integer, Value::from_fixnum(1), ne);
    }
    exact_number_error(env, value, ne)
}

fn convert_unit(env: *mut c_void, unit: Value, ne: Ne) -> RubyResult<Value> {
    let is = |name: &CStr| crate::value::intern_method_name(name, ne).map(|symbol| symbol.to_bits() == unit.to_bits());
    if is(c"millisecond")? {
        return Ok(Value::from_fixnum(1000));
    }
    if is(c"microsecond")? || is(c"usec")? {
        return Ok(Value::from_fixnum(1_000_000));
    }
    if is(c"nanosecond")? || is(c"nsec")? {
        return Ok(Value::from_fixnum(1_000_000_000));
    }
    let message = crate::format_start(c"unexpected unit: ", ne)?;
    send_with_arguments(env, message, c"<<", &[send_without_arguments(env, unit, c"inspect", ne)?], ne)?;
    let class = crate::top_level_constant(env, c"ArgumentError", ne)?;
    let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

// "UTC", "Z", and "-00:00" make a UTC time. Other zones, including "+00:00"
// and 0, make a time with a fixed offset.
fn zone_means_utc(zone: Value) -> bool {
    if !unsafe { crate::object::is_string(zone) } {
        return false;
    }
    let (bytes, length) = string_bytes(zone);
    let matches = |text: &[u8]| {
        if text.len() != length {
            return false;
        }
        let mut index = 0;
        while let Some(&byte) = text.get(index) {
            if byte_at(bytes, length, index) != byte {
                return false;
            }
            index = index.wrapping_add(1);
        }
        true
    };
    matches(b"UTC") || matches(b"Z") || matches(b"-00:00")
}

fn seconds_of(time: Value) -> i64 {
    state_of(time).integer.as_fixnum().unwrap_or(0)
}

// Keeps the instant and shows its wall clock at a fixed offset from UTC.
fn set_fixed_offset(time: Value, offset: i64, utc: bool) {
    let mut fields = utc_fields(seconds_of(time).wrapping_add(offset));
    fields.gmtoff = offset as c_long;
    let state = state_of(time);
    state.time = fields;
    state.mode = if utc { UTC } else { FIXED_OFFSET };
}

fn set_subsec(env: *mut c_void, time: Value, subsec: Value, ne: Ne) -> RubyResult<()> {
    if !is_zero(env, subsec, ne)? {
        state_of(time).subsec = subsec;
    }
    Ok(())
}

fn set_nanoseconds(env: *mut c_void, time: Value, nanoseconds: i64, ne: Ne) -> RubyResult<()> {
    if nanoseconds > 0 {
        state_of(time).subsec = rational(env, Value::from_fixnum(nanoseconds), Value::from_fixnum(1_000_000_000), ne)?;
    }
    Ok(())
}

fn set_microseconds(env: *mut c_void, time: Value, microseconds: Value, ne: Ne) -> RubyResult<()> {
    match microseconds.as_fixnum() {
        Some(number) if (0..1_000_000).contains(&number) => {
            if number != 0 {
                state_of(time).subsec = rational(env, microseconds, Value::from_fixnum(1_000_000), ne)?;
            }
            Ok(())
        }
        _ => pack_argument_error(env, b"subsecx out of range", ne).map(|_| ()),
    }
}

fn create(env: *mut c_void, class: Value, value: Value, mode: i32, ne: Ne) -> RubyResult<Value> {
    let result = allocate(class, ne)?;
    let negative = send_operation(env, value, c"<", Value::from_fixnum(0), ne)?.is_truthy();
    let (integer, subsec) = if negative {
        let floor = send_without_arguments(env, value, c"floor", ne)?;
        (send_without_arguments(env, floor, c"to_i", ne)?, send_operation(env, value, c"-", floor, ne)?)
    } else {
        let integer = send_without_arguments(env, value, c"to_i", ne)?;
        (integer, send_operation(env, value, c"-", integer, ne)?)
    };
    let seconds = integer.as_fixnum().unwrap_or(0);
    let state = state_of(result);
    state.time = if mode == UTC { utc_fields(seconds) } else { local_fields(seconds) };
    state.mode = mode;
    state.integer = integer;
    set_subsec(env, result, subsec, ne)?;
    Ok(result)
}

fn instant_as_utc(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let seconds = rational(env, state_of(time).integer, Value::from_fixnum(1), ne)?;
    create(env, time_class(env, ne)?, seconds, UTC, ne)
}

// The wall clock fields of this time, read as UTC.
fn wall_clock_as_utc(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let mut fields = state_of(time).time;
    let seconds = unsafe { timegm(&mut fields) };
    let seconds = rational(env, Value::from_fixnum(seconds), Value::from_fixnum(1), ne)?;
    create(env, time_class(env, ne)?, seconds, UTC, ne)
}

fn apply_zone(env: *mut c_void, time: Value, zone: Value, ne: Ne) -> RubyResult<()> {
    let instant = instant_as_utc(env, time, ne)?;
    let offset = normalize_timezone(env, zone, ZoneConversion::UtcToLocal, instant, ne)?;
    set_fixed_offset(time, offset, zone_means_utc(zone));
    Ok(())
}

// Fills the wall clock fields from Time.new/local/utc arguments. Absent
// arguments are None; nil arguments take the field's minimum.
fn build_time(env: *mut c_void, time: Value, fields: [Option<Value>; 6], ne: Ne) -> RubyResult<()> {
    let [year, month, mday, hour, min, sec] = fields;
    let mut tm = Tm::zeroed();
    tm.year = normalize_field(env, year.unwrap_or(Value::NIL), ne)?.wrapping_sub(1900) as c_int;
    tm.mday = 1;
    tm.isdst = -1;
    if let Some(month) = month {
        tm.mon = normalize_month(env, month, ne)? as c_int;
    }
    if let Some(mday) = mday {
        tm.mday = bounded_field(env, mday, 1, 31, ne)? as c_int;
    }
    if let Some(hour) = hour {
        tm.hour = bounded_field(env, hour, 0, 24, ne)? as c_int;
    }
    if let Some(min) = min {
        tm.min = bounded_field(env, min, 0, 59, ne)? as c_int;
    }
    if let Some(mut sec) = sec.filter(|sec| !sec.is_nil()) {
        if unsafe { crate::object::is_string(sec) } {
            sec = kernel_integer(env, sec, Some(Value::from_fixnum(10)), true, ne)?;
        }
        if is_integer(sec) {
            match sec.as_fixnum() {
                Some(seconds) if seconds >= 0 && seconds <= 59 => tm.sec = seconds as c_int,
                _ => return pack_argument_error(env, b"argument out of range", ne).map(|_| ()),
            }
        } else {
            let value = convert_rational(env, sec, ne)?;
            let parts = send_with_arguments(env, value, c"divmod", &[Value::from_fixnum(1)], ne)?;
            let whole = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(0)], ne)?;
            let fraction = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(1)], ne)?;
            tm.sec = whole.as_fixnum().unwrap_or(0) as c_int;
            set_subsec(env, time, fraction, ne)?;
        }
    }
    state_of(time).time = tm;
    Ok(())
}

fn fields_from(args: &MethodArgs, start: usize) -> [Option<Value>; 6] {
    let field = |index: usize| {
        let index = start.wrapping_add(index);
        if index < args.len() { Some(args.get(index)) } else { None }
    };
    [field(0), field(1), field(2), field(3), field(4), field(5)]
}

fn now(env: *mut c_void, class: Value, ne: Ne) -> RubyResult<Value> {
    let mut now = Timespec { seconds: 0, nanoseconds: 0 };
    unsafe { clock_gettime(0, &mut now) };
    let result = allocate(class, ne)?;
    let state = state_of(result);
    state.time = local_fields(now.seconds);
    state.mode = LOCALTIME;
    state.integer = Value::from_fixnum(now.seconds);
    set_nanoseconds(env, result, now.nanoseconds as i64, ne)?;
    Ok(result)
}

fn time_now(env: *mut c_void, class: Value, keywords: Keywords, ne: Ne) -> RubyResult<Value> {
    let result = now(env, class, ne)?;
    if let Some(zone) = keywords.get(0) {
        apply_zone(env, result, zone, ne)?;
    }
    Ok(result)
}

fn time_at(env: *mut c_void, class: Value, args: MethodArgs, keywords: Keywords, ne: Ne) -> RubyResult<Value> {
    let time = args.get(0);
    let given_time = is_time(env, time, ne)?;
    if given_time && args.len() > 1 {
        return exact_number_error(env, time, ne);
    }
    let result = if given_time {
        unsafe { crate::object::duplicate_value(env, time, ne) }?
    } else {
        let mut value = convert_rational(env, time, ne)?;
        if args.len() > 1 {
            let unit = if args.len() > 2 { args.get(2) } else { crate::value::intern_method_name(c"microsecond", ne)? };
            let scale = convert_unit(env, unit, ne)?;
            let subsec = convert_rational(env, args.get(1), ne)?;
            let fraction = send_operation(env, subsec, c"/", scale, ne)?;
            value = send_operation(env, value, c"+", fraction, ne)?;
        }
        create(env, class, value, LOCALTIME, ne)?
    };
    if let Some(zone) = keywords.get(0) {
        apply_zone(env, result, zone, ne)?;
        set_zone(result, c"UTC");
    }
    Ok(result)
}

fn time_local(env: *mut c_void, class: Value, args: MethodArgs, ne: Ne) -> RubyResult<Value> {
    let result = allocate(class, ne)?;
    build_time(env, result, fields_from(&args, 0), ne)?;
    let state = state_of(result);
    let seconds = unsafe { mktime(&mut state.time) };
    state.mode = LOCALTIME;
    state.integer = Value::from_fixnum(seconds);
    if args.len() > 6 && is_integer(args.get(6)) {
        set_microseconds(env, result, args.get(6), ne)?;
    }
    Ok(result)
}

fn time_new(env: *mut c_void, class: Value, args: MethodArgs, keywords: Keywords, ne: Ne) -> RubyResult<Value> {
    if args.len() == 0 {
        return now(env, class, ne);
    }
    if args.get(0).is_nil() {
        return crate::integer_methods::integer_error(env, c"TypeError", c"Year cannot be nil", ne);
    }
    let result = now(env, class, ne)?;
    state_of(result).subsec = Value::from_bits(0);
    build_time(env, result, fields_from(&args, 0), ne)?;
    let positional = if args.len() > 6 { args.get(6) } else { Value::NIL };
    let keyword = keywords.get(0).unwrap_or(Value::NIL);
    if !positional.is_nil() && !keyword.is_nil() {
        return pack_argument_error(env, b"timezone argument given as positional and keyword arguments", ne);
    }
    let zone = if positional.is_nil() { keyword } else { positional };
    if zone.is_nil() {
        let state = state_of(result);
        state.integer = Value::from_fixnum(unsafe { mktime(&mut state.time) });
        state.mode = LOCALTIME;
        return Ok(result);
    }
    let wall_clock = wall_clock_as_utc(env, result, ne)?;
    let offset = normalize_timezone(env, zone, ZoneConversion::LocalToUtc, wall_clock, ne)?;
    let seconds = unsafe { timegm(&mut state_of(result).time) };
    state_of(result).integer = Value::from_fixnum(seconds.wrapping_sub(offset));
    set_fixed_offset(result, offset, zone_means_utc(zone));
    Ok(result)
}

fn time_utc(env: *mut c_void, class: Value, args: MethodArgs, ne: Ne) -> RubyResult<Value> {
    let result = allocate(class, ne)?;
    build_time(env, result, fields_from(&args, 0), ne)?;
    let state = state_of(result);
    state.time.gmtoff = 0;
    let seconds = unsafe { timegm(&mut state.time) };
    state.mode = UTC;
    state.integer = Value::from_fixnum(seconds);
    let subsec = if args.len() > 6 { args.get(6) } else { Value::NIL };
    if subsec.is_nil() {
        return Ok(result);
    }
    let fraction = if is_integer(subsec) {
        match subsec.as_fixnum() {
            Some(number) if (0..1_000_000).contains(&number) => rational(env, subsec, Value::from_fixnum(1_000_000), ne)?,
            _ => return pack_argument_error(env, b"subsecx out of range", ne),
        }
    } else if crate::rational_object::rational_parts(subsec).is_some() {
        send_operation(env, subsec, c"/", Value::from_fixnum(1_000_000), ne)?
    } else {
        return exact_number_error(env, subsec, ne);
    };
    state_of(result).subsec = fraction;
    Ok(result)
}

fn to_r(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let result = rational(env, state_of(time).integer, Value::from_fixnum(1), ne)?;
    match subsec_of(time) {
        Some(subsec) => send_operation(env, result, c"+", subsec, ne),
        None => Ok(result),
    }
}

fn exact_operand(env: *mut c_void, other: Value, ne: Ne) -> RubyResult<Value> {
    if other.is_nil() || unsafe { crate::object::is_string(other) } || !responds_to(env, other, c"to_r", ne)? {
        return exact_number_error(env, other, ne);
    }
    send_without_arguments(env, other, c"to_r", ne)
}

// A time at `value` seconds in this time's mode and offset.
fn shifted(env: *mut c_void, time: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    let mode = state_of(time).mode;
    let result = create(env, time_class(env, ne)?, value, mode, ne)?;
    if mode != LOCALTIME {
        set_fixed_offset(result, state_of(time).time.gmtoff as i64, mode == UTC);
    }
    Ok(result)
}

fn time_add(env: *mut c_void, time: Value, other: Value, ne: Ne) -> RubyResult<Value> {
    if is_time(env, other, ne)? {
        return crate::integer_methods::integer_error(env, c"TypeError", c"time + time?", ne);
    }
    let other = exact_operand(env, other, ne)?;
    let sum = send_operation(env, to_r(env, time, ne)?, c"+", other, ne)?;
    shifted(env, time, sum, ne)
}

fn time_minus(env: *mut c_void, time: Value, other: Value, ne: Ne) -> RubyResult<Value> {
    if is_time(env, other, ne)? {
        let difference = send_operation(env, to_r(env, time, ne)?, c"-", to_r(env, other, ne)?, ne)?;
        return send_without_arguments(env, difference, c"to_f", ne);
    }
    let other = exact_operand(env, other, ne)?;
    let difference = send_operation(env, to_r(env, time, ne)?, c"-", other, ne)?;
    shifted(env, time, difference, ne)
}

fn subsec_or_zero(time: Value) -> Value {
    subsec_of(time).unwrap_or(Value::from_fixnum(0))
}

fn time_cmp(env: *mut c_void, time: Value, other: Value, ne: Ne) -> RubyResult<Value> {
    if is_time(env, other, ne)? {
        let order = send_operation(env, state_of(time).integer, c"<=>", state_of(other).integer, ne)?;
        if order.as_fixnum() != Some(0) {
            return Ok(order);
        }
        let left = send_without_arguments(env, subsec_or_zero(time), c"to_r", ne)?;
        let right = send_without_arguments(env, subsec_or_zero(other), c"to_r", ne)?;
        return send_operation(env, left, c"<=>", right, ne);
    }
    let result = send_operation(env, other, c"<=>", time, ne)?;
    if result.is_nil() {
        return Ok(result);
    }
    if send_operation(env, result, c">", Value::from_fixnum(0), ne)?.is_truthy() {
        return Ok(Value::from_fixnum(-1));
    }
    if send_operation(env, result, c"<", Value::from_fixnum(0), ne)?.is_truthy() {
        return Ok(Value::from_fixnum(1));
    }
    Ok(Value::from_fixnum(0))
}

fn time_eql(env: *mut c_void, time: Value, other: Value, ne: Ne) -> RubyResult<bool> {
    if !is_time(env, other, ne)? {
        return Ok(false);
    }
    if !send_operation(env, state_of(time).integer, c"==", state_of(other).integer, ne)?.is_truthy() {
        return Ok(false);
    }
    match (subsec_of(time), subsec_of(other)) {
        (Some(left), Some(right)) => Ok(send_operation(env, left, c"==", right, ne)?.is_truthy()),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn to_utc(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let value = to_r(env, time, ne)?;
    create(env, time_class(env, ne)?, value, UTC, ne)
}

fn time_gmtime(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    if state_of(time).mode == UTC {
        return Ok(time);
    }
    crate::assert_not_frozen(env, time, ne)?;
    let utc = to_utc(env, time, ne)?;
    let (source, target) = (state_of(utc), state_of(time));
    target.integer = source.integer;
    target.mode = source.mode;
    target.subsec = source.subsec;
    target.time = source.time;
    set_zone(time, c"UTC");
    Ok(time)
}

fn time_localtime(env: *mut c_void, time: Value, zone: Option<Value>, ne: Ne) -> RubyResult<Value> {
    crate::assert_not_frozen(env, time, ne)?;
    if let Some(zone) = zone.filter(|zone| !zone.is_nil()) {
        apply_zone(env, time, zone, ne)?;
        return Ok(time);
    }
    let fields = local_fields(seconds_of(time));
    let state = state_of(time);
    state.time = fields;
    state.mode = LOCALTIME;
    Ok(time)
}

// strftime with %z taken from tm_gmtoff, since Darwin's strftime uses the
// process timezone for it.
fn format_time(time: &Tm, format: *const u8, length: usize, encoding: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let mut normalized = Bytes::new();
    let mut index: usize = 0;
    while index < length {
        let byte = byte_at(format, length, index);
        let next = index.wrapping_add(1);
        if byte == b'%' && next < length {
            if byte_at(format, length, next) == b'z' {
                let offset = time.gmtoff as i64;
                normalized.push(if offset < 0 { b'-' } else { b'+' });
                let magnitude = offset.unsigned_abs();
                let hours = magnitude / 3600;
                let minutes = magnitude / 60 % 60;
                normalized.push(b'0'.wrapping_add((hours / 10 % 10) as u8));
                normalized.push(b'0'.wrapping_add((hours % 10) as u8));
                normalized.push(b'0'.wrapping_add((minutes / 10 % 10) as u8));
                normalized.push(b'0'.wrapping_add((minutes % 10) as u8));
                index = index.wrapping_add(2);
                continue;
            }
            normalized.push(byte);
            index = next;
        }
        normalized.push(byte_at(format, length, index));
        index = index.wrapping_add(1);
    }
    let format_length = normalized.length;
    normalized.push(0);
    let mut size: usize = 128;
    loop {
        let mut output = Bytes::new();
        let mut filled: usize = 0;
        while filled < size {
            output.push(0);
            filled = filled.wrapping_add(1);
        }
        let written = unsafe { strftime(output.data.cast(), size, normalized.data.cast(), time) };
        if written > 0 || format_length == 0 || size > 65536 {
            return crate::string_object::string_from_bytes(output.data, written, encoding, ne);
        }
        size = size.wrapping_mul(4);
    }
}

fn ascii() -> *mut c_void {
    unsafe { crate::string_object::nat_rust_ascii_encoding() }
}

fn format_literal(time: Value, format: &CStr, ne: Ne) -> RubyResult<Value> {
    let text = format.as_ptr().cast::<u8>();
    let mut length: usize = 0;
    while unsafe { text.wrapping_add(length).read() } != 0 {
        length = length.wrapping_add(1);
    }
    format_time(&state_of(time).time, text, length, ascii(), ne)
}

fn time_inspect(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let result = format_literal(time, c"%Y-%m-%d %H:%M:%S", ne)?;
    let push = |text: &[u8]| -> RubyResult<()> {
        let part = crate::string_object::string_from_bytes(text.as_ptr(), text.len(), ascii(), ne)?;
        send_with_arguments(env, result, c"<<", &[part], ne).map(|_| ())
    };
    if let Some(subsec) = subsec_of(time) {
        let scaled = send_operation(env, subsec, c"*", Value::from_fixnum(1_000_000_000), ne)?;
        let digits = send_without_arguments(env, send_without_arguments(env, scaled, c"to_i", ne)?, c"to_s", ne)?;
        let (bytes, length) = string_bytes(digits);
        let mut padded = [b'0'; 9];
        let mut index: usize = 0;
        while index < length && index < 9 {
            let target = if length < 9 { 9usize.wrapping_sub(length).wrapping_add(index) } else { index };
            if let Some(slot) = padded.get_mut(target) {
                *slot = byte_at(bytes, length, index);
            }
            index = index.wrapping_add(1);
        }
        let mut end: usize = 9;
        while end > 0 && padded.get(end.wrapping_sub(1)) == Some(&b'0') {
            end = end.wrapping_sub(1);
        }
        push(b".")?;
        let mut digit: usize = 0;
        while digit < end {
            push(&[padded.get(digit).copied().unwrap_or(b'0')])?;
            digit = digit.wrapping_add(1);
        }
    }
    let offset = state_of(time).time.gmtoff as i64;
    if offset == 0 {
        push(b" UTC")?;
    } else {
        let magnitude = offset.unsigned_abs();
        let digit = |value: u64| b'0'.wrapping_add((value % 10) as u8);
        push(&[
            b' ',
            if offset < 0 { b'-' } else { b'+' },
            digit(magnitude / 36000),
            digit(magnitude / 3600),
            digit((magnitude % 3600) / 600),
            digit((magnitude % 600) / 60),
        ])?;
    }
    Ok(result)
}

fn scaled_subsec(env: *mut c_void, time: Value, scale: i64, ne: Ne) -> RubyResult<Value> {
    match subsec_of(time) {
        Some(subsec) => {
            let scaled = send_operation(env, subsec, c"*", Value::from_fixnum(scale), ne)?;
            send_without_arguments(env, scaled, c"to_i", ne)
        }
        None => Ok(Value::from_fixnum(0)),
    }
}

fn time_zone(time: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(time);
    if state.mode == UTC {
        return crate::string_object::string_from_bytes(b"UTC".as_ptr(), 3, ascii(), ne);
    }
    if state.mode == FIXED_OFFSET || state.time.gmtoff != 0 || state.zone.is_null() {
        return Ok(Value::NIL);
    }
    let mut size: usize = 0;
    while unsafe { state.zone.wrapping_add(size).read() } != 0 {
        size = size.wrapping_add(1);
    }
    crate::string_object::string_from_bytes(state.zone.cast(), size, ascii(), ne)
}

fn field(value: c_int) -> Value {
    Value::from_fixnum(value as i64)
}

fn time_to_a(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let tm = state_of(time).time;
    let values = [
        field(tm.sec),
        field(tm.min),
        field(tm.hour),
        field(tm.mday),
        field(tm.mon.wrapping_add(1)),
        field(tm.year.wrapping_add(1900)),
        field(tm.wday),
        field(tm.yday.wrapping_add(1)),
        Value::from_bool(tm.isdst > 0),
        time_zone(time, ne)?,
    ];
    let (_, array) = crate::array_object::ArrayHandle::create(values.len(), ne)?;
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        send_with_arguments(env, array, c"<<", &[value], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

fn time_to_f(env: *mut c_void, time: Value, ne: Ne) -> RubyResult<Value> {
    let result = send_without_arguments(env, state_of(time).integer, c"to_f", ne)?;
    match subsec_of(time) {
        Some(subsec) => send_operation(env, result, c"+", subsec, ne),
        None => Ok(result),
    }
}

fn time_to_s(time: Value, ne: Ne) -> RubyResult<Value> {
    if state_of(time).time.gmtoff != 0 {
        format_literal(time, c"%Y-%m-%d %H:%M:%S %z", ne)
    } else {
        format_literal(time, c"%Y-%m-%d %H:%M:%S UTC", ne)
    }
}

fn time_strftime(env: *mut c_void, time: Value, format: Value, ne: Ne) -> RubyResult<Value> {
    let format = coerce_value(env, format, ValueConversion::String, ne)?;
    let (bytes, length) = string_bytes(format);
    let encoding = unsafe { crate::string_object::string_encoding(format.to_bits() as *mut c_void) };
    format_time(&state_of(time).time, bytes, length, encoding, ne)
}

fn optional(args: &MethodArgs, index: usize) -> Option<Value> {
    if index < args.len() { Some(args.get(index)) } else { None }
}

rust_method!(nat_rust_time_at, |env, class, args, keywords, _, ne| time_at(env, class, args, keywords, ne));
rust_method!(nat_rust_time_local, |env, class, args, _, _, ne| time_local(env, class, args, ne));
rust_method!(nat_rust_time_new, |env, class, args, keywords, _, ne| time_new(env, class, args, keywords, ne));
rust_method!(nat_rust_time_now, |env, class, _, keywords, _, ne| time_now(env, class, keywords, ne));
rust_method!(nat_rust_time_utc, |env, class, args, _, _, ne| time_utc(env, class, args, ne));
rust_method!(nat_rust_time_add, |env, time, args, _, _, ne| time_add(env, time, args.get(0), ne));
rust_method!(nat_rust_time_minus, |env, time, args, _, _, ne| time_minus(env, time, args.get(0), ne));
rust_method!(nat_rust_time_cmp, |env, time, args, _, _, ne| time_cmp(env, time, args.get(0), ne));
rust_method!(nat_rust_time_asctime, |_, time, _, _, _, ne| format_literal(time, c"%a %b %e %T %Y", ne));
rust_method!(nat_rust_time_eql, |env, time, args, _, _, ne| time_eql(env, time, args.get(0), ne).map(Value::from_bool));
rust_method!(nat_rust_time_getutc, |env, time, _, _, _, ne| to_utc(env, time, ne));
rust_method!(nat_rust_time_gmtime, |env, time, _, _, _, ne| time_gmtime(env, time, ne));
rust_method!(nat_rust_time_localtime, |env, time, args, _, _, ne| time_localtime(env, time, optional(&args, 0), ne));
rust_method!(nat_rust_time_utc_offset, |_, time, _, _, _, _| Ok(Value::from_fixnum(state_of(time).time.gmtoff as i64)));
rust_method!(nat_rust_time_isdst, |_, time, _, _, _, _| Ok(Value::from_bool(state_of(time).time.isdst > 0)));
rust_method!(nat_rust_time_hour, |_, time, _, _, _, _| Ok(field(state_of(time).time.hour)));
rust_method!(nat_rust_time_inspect, |env, time, _, _, _, ne| time_inspect(env, time, ne));
rust_method!(nat_rust_time_mday, |_, time, _, _, _, _| Ok(field(state_of(time).time.mday)));
rust_method!(nat_rust_time_min, |_, time, _, _, _, _| Ok(field(state_of(time).time.min)));
rust_method!(nat_rust_time_month, |_, time, _, _, _, _| Ok(field(state_of(time).time.mon.wrapping_add(1))));
rust_method!(nat_rust_time_nsec, |env, time, _, _, _, ne| scaled_subsec(env, time, 1_000_000_000, ne));
rust_method!(nat_rust_time_sec, |_, time, _, _, _, _| Ok(field(state_of(time).time.sec)));
rust_method!(nat_rust_time_strftime, |env, time, args, _, _, ne| time_strftime(env, time, args.get(0), ne));
rust_method!(nat_rust_time_subsec, |_, time, _, _, _, _| Ok(subsec_or_zero(time)));
rust_method!(nat_rust_time_to_a, |env, time, _, _, _, ne| time_to_a(env, time, ne));
rust_method!(nat_rust_time_to_f, |env, time, _, _, _, ne| time_to_f(env, time, ne));
rust_method!(nat_rust_time_to_i, |_, time, _, _, _, _| Ok(state_of(time).integer));
rust_method!(nat_rust_time_to_r, |env, time, _, _, _, ne| to_r(env, time, ne));
rust_method!(nat_rust_time_to_s, |_, time, _, _, _, ne| time_to_s(time, ne));
rust_method!(nat_rust_time_usec, |env, time, _, _, _, ne| scaled_subsec(env, time, 1_000_000, ne));
rust_method!(nat_rust_time_utc_p, |_, time, _, _, _, _| Ok(Value::from_bool(state_of(time).mode == UTC)));
rust_method!(nat_rust_time_wday, |_, time, _, _, _, _| Ok(field(state_of(time).time.wday)));
rust_method!(nat_rust_time_yday, |_, time, _, _, _, _| Ok(field(state_of(time).time.yday.wrapping_add(1))));
rust_method!(nat_rust_time_year, |_, time, _, _, _, _| Ok(field(state_of(time).time.year.wrapping_add(1900))));
rust_method!(nat_rust_time_zone, |_, time, _, _, _, ne| time_zone(time, ne));

fn date_strftime(env: *mut c_void, date: Value, args: crate::rust_call::CallArgs, ne: Ne) -> RubyResult<Value> {
    extern "C" {
        fn nat_rust_value_encoding(env: *mut c_void, value: Value) -> *mut c_void;
    }
    let format = args.get(0);
    if !unsafe { crate::object::is_string(format) } {
        return crate::implicit_conversion_error(env, format, c"String", ne);
    }
    let field = |name: &core::ffi::CStr| -> RubyResult<c_int> {
        let ivar = crate::value::intern_method_name(name, ne)?;
        let value = crate::send_with_arguments(env, date, c"instance_variable_get", &[ivar], ne)?;
        let value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer, ne)?;
        Ok(value.as_fixnum().unwrap_or(0) as c_int)
    };
    let mut time = Tm::zeroed();
    time.year = field(c"@year")?.wrapping_sub(1900);
    time.mon = field(c"@month")?.wrapping_sub(1);
    time.mday = field(c"@mday")?;
    let day = |method: &core::ffi::CStr| -> RubyResult<c_int> {
        Ok(crate::send_with_arguments(env, date, method, &[], ne)?.as_fixnum().unwrap_or(0) as c_int)
    };
    time.wday = day(c"wday")?;
    time.yday = day(c"yday")?.wrapping_sub(1);
    let pointer = format.to_bits() as *mut c_void;
    let encoding = unsafe { nat_rust_value_encoding(env, format) };
    format_time(&time, unsafe { crate::string_object::string_bytes_address(pointer) }, unsafe { crate::string_object::string_length_at(pointer) }, encoding, ne)
}

crate::rust_call::rust_call!(nat_rust_date_strftime, date_strftime);

unsafe fn time_exact_number_error(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::ClassOf(value), Part::Text(b" into an exact number")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// A Time is an object header followed by its TimeState. Rust lays the
// object out itself; there's no C++ class.
const TIME_STATE_OFFSET: usize = 48;
const TIME_SIZE: usize = TIME_STATE_OFFSET + core::mem::size_of::<TimeState>();

unsafe fn time_state(time: Value) -> *mut TimeState {
    (time.to_bits() as *const u8).wrapping_add(TIME_STATE_OFFSET) as *mut TimeState
}

/// Time.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_time(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate(klass, native_exception), payload) }
}

/// A copy of a Time with its own copy of the zone name, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Time and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_time_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let cell = crate::object::allocate_object(core::ptr::null_mut(), crate::object::TIME, TIME_SIZE, native_exception)?;
        let copy = Value::from_bits(cell as u64);
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(cell.cast()),
                crate::object::object_header(source.to_bits() as *const c_void),
            );
            time_state(copy).write(time_state(source).read());
        }
        let state = state_of(copy);
        if !state.zone.is_null() {
            state.zone = unsafe { strdup(state.zone) };
            state.time.zone = state.zone;
        }
        Ok(copy)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = state_of(Value::from_bits(object as u64));
    let status = unsafe { crate::nat_rust_visit_value(visitor, state.integer, native_exception, payload) };
    if !matches!(status, Status::Ok) || state.subsec.to_bits() == 0 {
        return status;
    }
    unsafe { crate::nat_rust_visit_value(visitor, state.subsec, native_exception, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { free(state_of(Value::from_bits(object as u64)).zone.cast()) };
}
