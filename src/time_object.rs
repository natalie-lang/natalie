// Time: construction, argument normalization, arithmetic, and formatting.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    array_packer::pack_argument_error,
    byte_buffer::Bytes,
    kernel_module::kernel_integer,
    responds_to,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_operation, send_with_arguments, send_without_arguments,
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_long, c_void, CStr};

const HOUR: i64 = 3600;
const MINUTE: i64 = 60;
const DAY: i64 = 24 * HOUR;

fn string_bytes(string: Value) -> alloc::vec::Vec<u8> {
    let pointer = string.to_bits() as *mut c_void;
    crate::string_object::string_to_vec(pointer)
}

fn byte_at(bytes: &[u8], length: usize, index: usize) -> u8 {
    if index < length {
        bytes.get(index).copied().unwrap_or(0)
    } else {
        0
    }
}

fn two_digits(bytes: &[u8], length: usize, index: usize) -> Option<i64> {
    let high = byte_at(bytes, length, index);
    let low = byte_at(bytes, length, index.wrapping_add(1));
    if !high.is_ascii_digit() || !low.is_ascii_digit() {
        return None;
    }
    Some((high.wrapping_sub(b'0') as i64).wrapping_mul(10).wrapping_add(low.wrapping_sub(b'0') as i64))
}

// Parses "UTC", a military zone letter, or "+HH:MM" with optional ":SS".
fn parse_offset(bytes: &[u8], length: usize) -> Option<Result<i64, ()>> {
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

fn offset_range_error(env: crate::env::EnvRef) -> RubyResult<(i64, Value)> {
    crate::array_packer::argument_error_bytes(env, b"utc_offset out of range")
}

// Keep these modes in sync with time_object.cpp.
#[derive(Clone, Copy, PartialEq)]
enum ZoneConversion {
    UtcToLocal,
    LocalToUtc,
}

fn epoch_seconds(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let seconds = send_without_arguments(env, time, c"to_i")?;
    coerce_value(env, seconds, ValueConversion::Integer)
}

// Days from 1970-01-01 to the given proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year.wrapping_sub(1) } else { year };
    let era =
        if year >= 0 { (year as u64 / 400) as i64 } else { (((year.wrapping_neg() as u64).wrapping_add(399) / 400) as i64).wrapping_neg() };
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
fn wall_clock_seconds(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let integer = time.as_fixnum().is_some() || crate::object::is_integer(time);
    if integer || !responds_to(env, time, c"year")? {
        return epoch_seconds(env, time);
    }
    let field = |name: &CStr| -> RubyResult<i64> {
        let value = send_without_arguments(env, time, name)?;
        fixnum_field(env, value)
    };
    let days = days_from_civil(field(c"year")?, field(c"mon")?, field(c"mday")?);
    let seconds = days
        .wrapping_mul(DAY)
        .wrapping_add(field(c"hour")?.wrapping_mul(HOUR))
        .wrapping_add(field(c"min")?.wrapping_mul(MINUTE))
        .wrapping_add(field(c"sec")?);
    Ok(Value::from_fixnum(seconds))
}

fn normalize_timezone(env: crate::env::EnvRef, mut value: Value, conversion: ZoneConversion, time: Value) -> RubyResult<(i64, Value)> {
    if crate::object::is_string(value) || responds_to(env, value, c"to_str")? {
        let string = coerce_value(env, value, ValueConversion::String)?;
        let bytes_copy = string_bytes(string);
        let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
        return match parse_offset(bytes, length) {
            Some(Ok(offset)) => Ok((offset, Value::NIL)),
            Some(Err(())) => offset_range_error(env),
            None => {
                let mut message = Bytes::new();
                message.extend(b"\"+HH:MM\", \"-HH:MM\", \"UTC\" or \"A\"..\"I\",\"K\"..\"Z\" expected for utc_offset: ");
                let mut index = 0;
                while index < length {
                    message.push(byte_at(bytes, length, index));
                    index = index.wrapping_add(1);
                }
                crate::array_packer::argument_error_bytes(env, &message)
            }
        };
    }
    let method = match conversion {
        ZoneConversion::UtcToLocal => c"utc_to_local",
        ZoneConversion::LocalToUtc => c"local_to_utc",
    };
    let mut zone = Value::NIL;
    // A timezone object converts the time, and the offset is the difference
    // between the two times in seconds, as in MRI.
    {
        if responds_to(env, value, method)? {
            zone = value;
            let converted = send_with_arguments(env, value, method, &[time])?;
            let converted =
                if conversion == ZoneConversion::UtcToLocal { wall_clock_seconds(env, converted)? } else { epoch_seconds(env, converted)? };
            let original = epoch_seconds(env, time)?;
            value = if conversion == ZoneConversion::LocalToUtc {
                send_operation(env, original, c"-", converted)?
            } else {
                send_operation(env, converted, c"-", original)?
            };
        }
    }
    if value.as_fixnum().is_some() || crate::object::is_integer(value) || responds_to(env, value, c"to_int")? {
        let seconds = coerce_value(env, value, ValueConversion::Integer)?.as_fixnum();
        return match seconds {
            Some(seconds) if seconds > -DAY && seconds < DAY => Ok((seconds, zone)),
            _ => offset_range_error(env),
        };
    }
    exact_number_error(env, value)
}

fn fixnum_field(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => pack_argument_error(env, b"argument out of range").map(|_| 0),
    }
}

fn normalize_field(env: crate::env::EnvRef, mut value: Value) -> RubyResult<i64> {
    let integer = value.as_fixnum().is_some() || crate::object::is_integer(value);
    if !integer && responds_to(env, value, c"to_i")? {
        value = send_without_arguments(env, value, c"to_i")?;
    }
    fixnum_field(env, value)
}

const MONTHS: [&[u8; 3]; 12] = [b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec"];

fn month_out_of_range(env: crate::env::EnvRef) -> RubyResult<i64> {
    pack_argument_error(env, b"mon out of range").map(|_| 0)
}

fn normalize_month(env: crate::env::EnvRef, mut value: Value) -> RubyResult<i64> {
    if value.is_nil() {
        return Ok(0);
    }
    let integer = value.as_fixnum().is_some() || crate::object::is_integer(value);
    if !integer {
        if crate::object::is_string(value) || responds_to(env, value, c"to_str")? {
            let string = coerce_value(env, value, ValueConversion::String)?;
            let bytes_copy = string_bytes(string);
            let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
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
            let number = kernel_integer(env, string, Some(Value::from_fixnum(10)), true)?;
            return match number.as_fixnum() {
                Some(number) if number >= 1 && number <= 12 => Ok(number.wrapping_sub(1)),
                _ => month_out_of_range(env),
            };
        }
        if responds_to(env, value, c"to_int")? {
            value = coerce_value(env, value, ValueConversion::Integer)?;
        }
    }
    if value.as_fixnum().is_none() && !crate::object::is_integer(value) {
        conversion_error(env, value, c"Integer", ConversionError::Implicit)?;
    }
    match value.as_fixnum() {
        Some(number) if number >= 1 && number <= 12 => Ok(number.wrapping_sub(1)),
        _ => month_out_of_range(env),
    }
}

fn bounded_field(env: crate::env::EnvRef, value: Value, minimum: i64, maximum: i64) -> RubyResult<i64> {
    if value.is_nil() {
        return Ok(minimum);
    }
    let number = normalize_field(env, value)?;
    if number < minimum || number > maximum {
        return pack_argument_error(env, b"argument out of range").map(|_| 0);
    }
    Ok(number)
}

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

// A zero subsec word means no fractional seconds. Named zones restored
// from Marshal and Ruby timezone objects are traced alongside the instant.
#[repr(C)]
#[derive(Clone, Copy)]
struct TimeState {
    integer: Value,
    subsec: Value,
    zone_object: Value,
    time: Tm,
    zone: *mut c_char,
    mode: i32,
}

extern "C" {
    fn tzset();
    fn localtime_r(seconds: *const i64, result: *mut Tm) -> *mut Tm;
    fn gmtime_r(seconds: *const i64, result: *mut Tm) -> *mut Tm;
    fn mktime(time: *mut Tm) -> i64;
    fn timegm(time: *mut Tm) -> i64;
    fn strftime(output: *mut c_char, size: usize, format: *const c_char, time: *const Tm) -> usize;
    fn strdup(text: *const c_char) -> *mut c_char;
    fn free(pointer: *mut c_void);
}

// Callers must not hold the reference across another `state_of` call for
// the same Time.
fn time_state_slot(time: Value) -> *mut TimeState {
    match crate::object::Gc::<TimeObject>::from_value(time) {
        Some(time) => unsafe { core::ptr::addr_of_mut!((*time.as_ptr()).state) },
        None => crate::abort(),
    }
}

// Time state is copied in and out under the GC lock, so threads sharing a
// Time can't tear it.
fn time_state(time: Value) -> TimeState {
    let _lock = crate::gc::GcLock::new();
    unsafe { *time_state_slot(time) }
}

fn set_time_state(time: Value, state: TimeState) {
    let _lock = crate::gc::GcLock::new();
    unsafe { *time_state_slot(time) = state };
}

// Changes a Time's state. `change` must not touch other Times.
fn update_time(time: Value, change: impl FnOnce(&mut TimeState)) {
    let _lock = crate::gc::GcLock::new();
    change(unsafe { &mut *time_state_slot(time) });
}

fn subsec_of(time: Value) -> Option<Value> {
    let subsec = time_state(time).subsec;
    if subsec.to_bits() == 0 {
        None
    } else {
        Some(subsec)
    }
}

// libc can reuse tm_zone after a change to TZ. Keep our own copy.
fn set_local_state(time: Value, mut state: TimeState) {
    let zone = state.time.zone;
    let copy = if zone.is_null() { core::ptr::null_mut() } else { unsafe { strdup(zone) } };
    state.zone_object = Value::NIL;
    state.zone = copy;
    state.time.zone = copy;
    update_time(time, |current| {
        unsafe { free(current.zone.cast()) };
        *current = state;
    });
}

fn allocate(class: Value) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(class.to_bits() as *mut c_void, crate::object::TIME, TIME_SIZE)?;
    Ok(Value::from_bits(cell as u64))
}

fn time_class(env: crate::env::EnvRef) -> RubyResult<Value> {
    crate::top_level_constant(env, c"Time")
}

fn is_time(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    let class = time_class(env)?;
    Ok(send_with_arguments(env, value, c"is_a?", &[class])?.is_truthy())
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

fn utc_seconds(time: &mut Tm) -> i64 {
    let fields = *time;
    let seconds = unsafe { timegm(time) };
    if seconds != -1 {
        return seconds;
    }

    // Darwin's timegm can reject early dates that gmtime_r represents.
    let days = days_from_civil(i64::from(fields.year).wrapping_add(1900), i64::from(fields.mon).wrapping_add(1), i64::from(fields.mday));
    let seconds = days
        .wrapping_mul(DAY)
        .wrapping_add(i64::from(fields.hour).wrapping_mul(HOUR))
        .wrapping_add(i64::from(fields.min).wrapping_mul(MINUTE))
        .wrapping_add(i64::from(fields.sec));
    *time = utc_fields(seconds);
    seconds
}

fn rational(env: crate::env::EnvRef, numerator: Value, denominator: Value) -> RubyResult<Value> {
    crate::kernel_module::kernel_rational(env, numerator, Some(denominator), true)
}

fn exact_number_error<T>(env: crate::env::EnvRef, value: Value) -> RubyResult<T> {
    time_exact_number_error(env, value)?;
    unreachable_result()
}

fn unreachable_result<T>() -> RubyResult<T> {
    crate::abort()
}

fn is_integer(value: Value) -> bool {
    value.as_fixnum().is_some() || crate::object::is_integer(value)
}

fn is_zero(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    Ok(send_without_arguments(env, value, c"zero?")?.is_truthy())
}

fn convert_rational(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if is_integer(value) {
        return rational(env, value, Value::from_fixnum(1));
    }
    if crate::rational_object::rational_parts(value).is_some() {
        return Ok(value);
    }
    let to_int = responds_to(env, value, c"to_int")?;
    if to_int && responds_to(env, value, c"to_r")? {
        return send_without_arguments(env, value, c"to_r");
    }
    if to_int {
        let integer = coerce_value(env, value, ValueConversion::Integer)?;
        return rational(env, integer, Value::from_fixnum(1));
    }
    exact_number_error(env, value)
}

fn convert_unit(env: crate::env::EnvRef, unit: Value) -> RubyResult<Value> {
    let is = |name: &CStr| crate::value::intern_method_name(name).map(|symbol| symbol.to_bits() == unit.to_bits());
    if is(c"millisecond")? {
        return Ok(Value::from_fixnum(1000));
    }
    if is(c"microsecond")? || is(c"usec")? {
        return Ok(Value::from_fixnum(1_000_000));
    }
    if is(c"nanosecond")? || is(c"nsec")? {
        return Ok(Value::from_fixnum(1_000_000_000));
    }
    let message = crate::format_start(c"unexpected unit: ")?;
    send_with_arguments(env, message, c"<<", &[send_without_arguments(env, unit, c"inspect")?])?;
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

// "UTC", "Z", and "-00:00" make a UTC time. Other zones, including "+00:00"
// and 0, make a time with a fixed offset.
fn zone_means_utc(zone: Value) -> bool {
    if !crate::object::is_string(zone) {
        return false;
    }
    let bytes_copy = string_bytes(zone);
    let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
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
    time_state(time).integer.as_fixnum().unwrap_or(0)
}

// Keeps the instant and shows its wall clock at a fixed offset from UTC.
fn set_fixed_offset(time: Value, offset: i64, utc: bool, zone_object: Value) {
    let mut fields = utc_fields(seconds_of(time).wrapping_add(offset));
    fields.gmtoff = offset as c_long;
    update_time(time, |state| {
        state.time = fields;
        state.zone_object = zone_object;
        state.mode = if utc { UTC } else { FIXED_OFFSET };
    });
}

fn set_subsec(env: crate::env::EnvRef, time: Value, subsec: Value) -> RubyResult<()> {
    if !is_zero(env, subsec)? {
        update_time(time, |state| state.subsec = subsec);
    }
    Ok(())
}

fn set_nanoseconds(env: crate::env::EnvRef, time: Value, nanoseconds: i64) -> RubyResult<()> {
    if nanoseconds > 0 {
        let value = rational(env, Value::from_fixnum(nanoseconds), Value::from_fixnum(1_000_000_000))?;
        update_time(time, |state| state.subsec = value);
    }
    Ok(())
}

fn set_microseconds(env: crate::env::EnvRef, time: Value, microseconds: Value) -> RubyResult<()> {
    match microseconds.as_fixnum() {
        Some(number) if (0..1_000_000).contains(&number) => {
            if number != 0 {
                let value = rational(env, microseconds, Value::from_fixnum(1_000_000))?;
                update_time(time, |state| state.subsec = value);
            }
            Ok(())
        }
        _ => pack_argument_error(env, b"subsecx out of range").map(|_| ()),
    }
}

fn create(env: crate::env::EnvRef, class: Value, value: Value, mode: i32) -> RubyResult<Value> {
    let result = allocate(class)?;
    let negative = send_operation(env, value, c"<", Value::from_fixnum(0))?.is_truthy();
    let (integer, subsec) = if negative {
        let floor = send_without_arguments(env, value, c"floor")?;
        (send_without_arguments(env, floor, c"to_i")?, send_operation(env, value, c"-", floor)?)
    } else {
        let integer = send_without_arguments(env, value, c"to_i")?;
        (integer, send_operation(env, value, c"-", integer)?)
    };
    let seconds = integer.as_fixnum().unwrap_or(0);
    let mut state = time_state(result);
    state.time = if mode == UTC { utc_fields(seconds) } else { local_fields(seconds) };
    state.mode = mode;
    state.integer = integer;
    if mode == LOCALTIME {
        set_local_state(result, state);
    } else {
        set_time_state(result, state);
    }
    set_subsec(env, result, subsec)?;
    Ok(result)
}

fn instant_as_utc(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let seconds = rational(env, time_state(time).integer, Value::from_fixnum(1))?;
    create(env, time_class(env)?, seconds, UTC)
}

// The wall clock fields of this time, read as UTC.
fn wall_clock_as_utc(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let mut fields = time_state(time).time;
    let seconds = utc_seconds(&mut fields);
    let seconds = rational(env, Value::from_fixnum(seconds), Value::from_fixnum(1))?;
    create(env, time_class(env)?, seconds, UTC)
}

fn apply_zone(env: crate::env::EnvRef, time: Value, zone: Value) -> RubyResult<()> {
    let instant = instant_as_utc(env, time)?;
    let (offset, object) = normalize_timezone(env, zone, ZoneConversion::UtcToLocal, instant)?;
    set_fixed_offset(time, offset, zone_means_utc(zone), object);
    Ok(())
}

// Fills the wall clock fields from Time.new/local/utc arguments. Absent
// arguments are None; nil arguments take the field's minimum.
fn build_time(env: crate::env::EnvRef, time: Value, fields: [Option<Value>; 6]) -> RubyResult<()> {
    let [year, month, mday, hour, min, sec] = fields;
    let mut tm = Tm::zeroed();
    tm.year = normalize_field(env, year.unwrap_or(Value::NIL))?.wrapping_sub(1900) as c_int;
    tm.mday = 1;
    tm.isdst = -1;
    if let Some(month) = month {
        tm.mon = normalize_month(env, month)? as c_int;
    }
    if let Some(mday) = mday {
        tm.mday = bounded_field(env, mday, 1, 31)? as c_int;
    }
    if let Some(hour) = hour {
        tm.hour = bounded_field(env, hour, 0, 24)? as c_int;
    }
    if let Some(min) = min {
        tm.min = bounded_field(env, min, 0, 59)? as c_int;
    }
    if let Some(mut sec) = sec.filter(|sec| !sec.is_nil()) {
        if crate::object::is_string(sec) {
            sec = kernel_integer(env, sec, Some(Value::from_fixnum(10)), true)?;
        }
        if is_integer(sec) {
            match sec.as_fixnum() {
                Some(seconds) if (0..=60).contains(&seconds) => tm.sec = seconds as c_int,
                _ => return pack_argument_error(env, b"argument out of range").map(|_| ()),
            }
        } else {
            let value = convert_rational(env, sec)?;
            let parts = send_with_arguments(env, value, c"divmod", &[Value::from_fixnum(1)])?;
            let whole = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(0)])?;
            let fraction = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(1)])?;
            tm.sec = whole.as_fixnum().unwrap_or(0) as c_int;
            set_subsec(env, time, fraction)?;
        }
    }
    update_time(time, |state| state.time = tm);
    Ok(())
}

fn fields_from(args: &MethodArgs, start: usize) -> [Option<Value>; 6] {
    let field = |index: usize| {
        let index = start.wrapping_add(index);
        if index < args.len() {
            Some(args.get(index))
        } else {
            None
        }
    };
    [field(0), field(1), field(2), field(3), field(4), field(5)]
}

fn now(env: crate::env::EnvRef, class: Value) -> RubyResult<Value> {
    let now = crate::sys::clock_gettime(0).unwrap_or_default();
    let result = allocate(class)?;
    let mut state = time_state(result);
    state.time = local_fields(now.seconds);
    state.mode = LOCALTIME;
    state.integer = Value::from_fixnum(now.seconds);
    set_local_state(result, state);
    set_nanoseconds(env, result, now.nanoseconds as i64)?;
    Ok(result)
}

fn time_now(env: crate::env::EnvRef, class: Value, keywords: Keywords) -> RubyResult<Value> {
    let result = now(env, class)?;
    if let Some(zone) = keywords.get(0) {
        apply_zone(env, result, zone)?;
    }
    Ok(result)
}

fn time_at(env: crate::env::EnvRef, class: Value, args: MethodArgs, keywords: Keywords) -> RubyResult<Value> {
    let time = args.get(0);
    let given_time = is_time(env, time)?;
    if given_time && args.len() > 1 {
        return exact_number_error(env, time);
    }
    let result = if given_time {
        crate::object::duplicate_value(env, time)?
    } else {
        let mut value = convert_rational(env, time)?;
        if args.len() > 1 {
            let unit = if args.len() > 2 { args.get(2) } else { crate::value::intern_method_name(c"microsecond")? };
            let scale = convert_unit(env, unit)?;
            let subsec = convert_rational(env, args.get(1))?;
            let fraction = send_operation(env, subsec, c"/", scale)?;
            value = send_operation(env, value, c"+", fraction)?;
        }
        create(env, class, value, LOCALTIME)?
    };
    if let Some(zone) = keywords.get(0) {
        apply_zone(env, result, zone)?;
    }
    Ok(result)
}

fn time_local(env: crate::env::EnvRef, class: Value, args: MethodArgs) -> RubyResult<Value> {
    let result = allocate(class)?;
    build_time(env, result, fields_from(&args, 0))?;
    let mut state = time_state(result);
    let seconds = unsafe { mktime(&mut state.time) };
    state.mode = LOCALTIME;
    state.integer = Value::from_fixnum(seconds);
    set_local_state(result, state);
    if args.len() > 6 && is_integer(args.get(6)) {
        set_microseconds(env, result, args.get(6))?;
    }
    Ok(result)
}

fn time_new(env: crate::env::EnvRef, class: Value, args: MethodArgs, keywords: Keywords) -> RubyResult<Value> {
    if args.len() == 0 {
        return now(env, class);
    }
    if args.get(0).is_nil() {
        return crate::integer_methods::integer_error(env, c"TypeError", c"Year cannot be nil");
    }
    let result = now(env, class)?;
    update_time(result, |state| state.subsec = Value::from_bits(0));
    build_time(env, result, fields_from(&args, 0))?;
    let positional = if args.len() > 6 { args.get(6) } else { Value::NIL };
    let keyword = keywords.get(0).unwrap_or(Value::NIL);
    if !positional.is_nil() && !keyword.is_nil() {
        return pack_argument_error(env, b"timezone argument given as positional and keyword arguments");
    }
    let zone = if positional.is_nil() { keyword } else { positional };
    if zone.is_nil() {
        let mut state = time_state(result);
        state.integer = Value::from_fixnum(unsafe { mktime(&mut state.time) });
        state.mode = LOCALTIME;
        set_local_state(result, state);
        return Ok(result);
    }
    let wall_clock = wall_clock_as_utc(env, result)?;
    let (offset, object) = normalize_timezone(env, zone, ZoneConversion::LocalToUtc, wall_clock)?;
    let mut fields = time_state(result).time;
    let seconds = utc_seconds(&mut fields);
    update_time(result, |state| state.time = fields);
    update_time(result, |state| state.integer = Value::from_fixnum(seconds.wrapping_sub(offset)));
    set_fixed_offset(result, offset, zone_means_utc(zone), object);
    Ok(result)
}

fn time_utc(env: crate::env::EnvRef, class: Value, args: MethodArgs) -> RubyResult<Value> {
    let result = allocate(class)?;
    build_time(env, result, fields_from(&args, 0))?;
    let mut state = time_state(result);
    state.time.gmtoff = 0;
    let seconds = utc_seconds(&mut state.time);
    state.mode = UTC;
    state.integer = Value::from_fixnum(seconds);
    set_time_state(result, state);
    let subsec = if args.len() > 6 { args.get(6) } else { Value::NIL };
    if subsec.is_nil() {
        return Ok(result);
    }
    let fraction = if is_integer(subsec) {
        match subsec.as_fixnum() {
            Some(number) if (0..1_000_000).contains(&number) => rational(env, subsec, Value::from_fixnum(1_000_000))?,
            _ => return pack_argument_error(env, b"subsecx out of range"),
        }
    } else if crate::rational_object::rational_parts(subsec).is_some() {
        send_operation(env, subsec, c"/", Value::from_fixnum(1_000_000))?
    } else {
        return exact_number_error(env, subsec);
    };
    update_time(result, |state| state.subsec = fraction);
    Ok(result)
}

fn to_r(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let result = rational(env, time_state(time).integer, Value::from_fixnum(1))?;
    match subsec_of(time) {
        Some(subsec) => send_operation(env, result, c"+", subsec),
        None => Ok(result),
    }
}

fn exact_operand(env: crate::env::EnvRef, other: Value) -> RubyResult<Value> {
    if other.is_nil() || crate::object::is_string(other) || !responds_to(env, other, c"to_r")? {
        return exact_number_error(env, other);
    }
    send_without_arguments(env, other, c"to_r")
}

// A time at `value` seconds in this time's mode and offset.
fn shifted(env: crate::env::EnvRef, time: Value, value: Value) -> RubyResult<Value> {
    let state = time_state(time);
    let result = create(env, time_class(env)?, value, state.mode)?;
    if state.mode != LOCALTIME {
        set_fixed_offset(result, state.time.gmtoff as i64, state.mode == UTC, state.zone_object);
    }
    Ok(result)
}

fn time_add(env: crate::env::EnvRef, time: Value, other: Value) -> RubyResult<Value> {
    if is_time(env, other)? {
        return crate::integer_methods::integer_error(env, c"TypeError", c"time + time?");
    }
    let other = exact_operand(env, other)?;
    let sum = send_operation(env, to_r(env, time)?, c"+", other)?;
    shifted(env, time, sum)
}

fn time_minus(env: crate::env::EnvRef, time: Value, other: Value) -> RubyResult<Value> {
    if is_time(env, other)? {
        let difference = send_operation(env, to_r(env, time)?, c"-", to_r(env, other)?)?;
        return send_without_arguments(env, difference, c"to_f");
    }
    let other = exact_operand(env, other)?;
    let difference = send_operation(env, to_r(env, time)?, c"-", other)?;
    shifted(env, time, difference)
}

fn subsec_or_zero(time: Value) -> Value {
    subsec_of(time).unwrap_or(Value::from_fixnum(0))
}

fn time_cmp(env: crate::env::EnvRef, time: Value, other: Value) -> RubyResult<Value> {
    if is_time(env, other)? {
        let order = send_operation(env, time_state(time).integer, c"<=>", time_state(other).integer)?;
        if order.as_fixnum() != Some(0) {
            return Ok(order);
        }
        let left = send_without_arguments(env, subsec_or_zero(time), c"to_r")?;
        let right = send_without_arguments(env, subsec_or_zero(other), c"to_r")?;
        return send_operation(env, left, c"<=>", right);
    }
    let result = send_operation(env, other, c"<=>", time)?;
    if result.is_nil() {
        return Ok(result);
    }
    if send_operation(env, result, c">", Value::from_fixnum(0))?.is_truthy() {
        return Ok(Value::from_fixnum(-1));
    }
    if send_operation(env, result, c"<", Value::from_fixnum(0))?.is_truthy() {
        return Ok(Value::from_fixnum(1));
    }
    Ok(Value::from_fixnum(0))
}

fn time_eql(env: crate::env::EnvRef, time: Value, other: Value) -> RubyResult<bool> {
    if !is_time(env, other)? {
        return Ok(false);
    }
    if !send_operation(env, time_state(time).integer, c"==", time_state(other).integer)?.is_truthy() {
        return Ok(false);
    }
    match (subsec_of(time), subsec_of(other)) {
        (Some(left), Some(right)) => Ok(send_operation(env, left, c"==", right)?.is_truthy()),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn to_utc(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let value = to_r(env, time)?;
    create(env, time_class(env)?, value, UTC)
}

fn time_gmtime(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    if time_state(time).mode == UTC {
        return Ok(time);
    }
    crate::assert_not_frozen(env, time)?;
    let utc = to_utc(env, time)?;
    let source = time_state(utc);
    update_time(time, |target| {
        target.integer = source.integer;
        target.mode = source.mode;
        target.zone_object = Value::NIL;
        target.subsec = source.subsec;
        target.time = source.time;
    });
    Ok(time)
}

fn time_localtime(env: crate::env::EnvRef, time: Value, zone: Option<Value>) -> RubyResult<Value> {
    crate::assert_not_frozen(env, time)?;
    if let Some(zone) = zone.filter(|zone| !zone.is_nil()) {
        apply_zone(env, time, zone)?;
        return Ok(time);
    }
    let fields = local_fields(seconds_of(time));
    let mut state = time_state(time);
    state.time = fields;
    state.mode = LOCALTIME;
    set_local_state(time, state);
    Ok(time)
}

fn iso_week_year(time: &Tm) -> i64 {
    let year = i64::from(time.year).wrapping_add(1900);
    let weekday = if time.wday == 0 { 7 } else { time.wday };
    // The Thursday of an ISO week determines which year owns the week.
    let thursday = time.mday.wrapping_add(4).wrapping_sub(weekday);
    match time.mon {
        0 if thursday < 1 => year.wrapping_sub(1),
        11 if thursday > 31 => year.wrapping_add(1),
        _ => year,
    }
}

fn push_padded_year(output: &mut Bytes, year: i64, width: usize) {
    if year < 0 {
        output.push(b'-');
    }
    let start = output.len();
    let mut remaining = year.unsigned_abs();
    loop {
        output.push(b'0'.wrapping_add((remaining % 10) as u8));
        remaining /= 10;
        if remaining == 0 {
            break;
        }
    }
    let mut digits = output.len().wrapping_sub(start);
    while digits < width {
        output.push(b'0');
        digits = digits.wrapping_add(1);
    }
    output.reverse_from(start);
}

// Normalize directives whose libc behavior differs from Ruby's.
fn format_time(
    time: &Tm,
    format: &[u8],
    length: usize,
    encoding: *mut c_void,
    zone: Option<&[u8]>,
    seconds: Option<&[u8]>,
) -> RubyResult<Value> {
    let mut normalized = Bytes::new();
    let mut index: usize = 0;
    while index < length {
        let byte = byte_at(format, length, index);
        let next = index.wrapping_add(1);
        if byte == b'%' && next < length {
            let directive = byte_at(format, length, next);
            if let Some(zone) = zone.filter(|_| directive == b'Z') {
                normalized.extend(zone);
                index = index.wrapping_add(2);
                continue;
            }
            if let Some(seconds) = seconds.filter(|_| directive == b's') {
                normalized.extend(seconds);
                index = index.wrapping_add(2);
                continue;
            }
            if directive == b'G' || directive == b'g' {
                let year = iso_week_year(time);
                if directive == b'G' {
                    push_padded_year(&mut normalized, year, 4);
                } else {
                    let year_in_century = (year.unsigned_abs() % 100) as i64;
                    let year_in_century =
                        if year < 0 && year_in_century != 0 { 100i64.wrapping_sub(year_in_century) } else { year_in_century };
                    push_padded_year(&mut normalized, year_in_century, 2);
                }
                index = index.wrapping_add(2);
                continue;
            }
            if directive == b'z' {
                // Darwin's strftime uses the process timezone for %z.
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
    let format_length = normalized.len();
    normalized.push(0);
    if normalized.failed {
        return crate::errors::raise_no_memory();
    }
    let mut size: usize = 128;
    loop {
        let mut output = Bytes::new();
        let mut filled: usize = 0;
        while filled < size {
            output.push(0);
            filled = filled.wrapping_add(1);
        }
        if output.failed {
            return crate::errors::raise_no_memory();
        }
        let written = unsafe { strftime(output.as_mut_ptr().cast(), output.len(), normalized.as_ptr().cast(), time) };
        if written > 0 || format_length == 0 || size > 65536 {
            return crate::string_object::string_from_slice(&output[..written], encoding);
        }
        size = size.wrapping_mul(4);
    }
}

fn ascii() -> *mut c_void {
    crate::encoding::nat_rust_ascii_encoding()
}

fn format_literal(time: Value, format: &CStr) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let text = format.to_bytes();
    format_time(&time_state(time).time, text, text.len(), ascii(), None, None)
}

fn time_inspect(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let result = format_literal(time, c"%Y-%m-%d %H:%M:%S")?;
    let push = |text: &[u8]| -> RubyResult<()> {
        let part = crate::string_object::string_from_slice(&text[..], ascii())?;
        send_with_arguments(env, result, c"<<", &[part]).map(|_| ())
    };
    if let Some(subsec) = subsec_of(time) {
        let scaled = send_operation(env, subsec, c"*", Value::from_fixnum(1_000_000_000))?;
        let digits = send_without_arguments(env, send_without_arguments(env, scaled, c"to_i")?, c"to_s")?;
        let bytes_copy = string_bytes(digits);
        let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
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
    let offset = time_state(time).time.gmtoff as i64;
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

fn scaled_subsec(env: crate::env::EnvRef, time: Value, scale: i64) -> RubyResult<Value> {
    match subsec_of(time) {
        Some(subsec) => {
            let scaled = send_operation(env, subsec, c"*", Value::from_fixnum(scale))?;
            send_without_arguments(env, scaled, c"to_i")
        }
        None => Ok(Value::from_fixnum(0)),
    }
}

fn time_zone(time: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let state = time_state(time);
    if state.mode == UTC {
        return crate::string_object::string_from_slice(b"UTC", ascii());
    }
    if state.mode == FIXED_OFFSET {
        return Ok(state.zone_object);
    }
    if state.zone.is_null() {
        return Ok(Value::NIL);
    }
    let zone = unsafe { CStr::from_ptr(state.zone) };
    crate::string_object::string_from_slice(zone.to_bytes(), ascii())
}

fn restore_zone(env: crate::env::EnvRef, _: Value, args: crate::rust_call::CallArgs) -> RubyResult<Value> {
    let time = args.get(0);
    if Gc::<TimeObject>::from_value(time).is_none() {
        return crate::integer_methods::integer_error(env, c"TypeError", c"expected a Time");
    }
    crate::assert_not_frozen(env, time)?;
    update_time(time, |state| state.zone_object = args.get(1));
    Ok(time)
}

crate::rust_call::rust_call!(nat_rust_time_restore_zone, restore_zone);

fn field(value: c_int) -> Value {
    Value::from_fixnum(value as i64)
}

fn time_to_a(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let tm = time_state(time).time;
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
        time_zone(time)?,
    ];
    let (_, array) = Gc::<ArrayObject>::create(values.len())?;
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        send_with_arguments(env, array, c"<<", &[value])?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

fn time_to_f(env: crate::env::EnvRef, time: Value) -> RubyResult<Value> {
    let result = send_without_arguments(env, time_state(time).integer, c"to_f")?;
    match subsec_of(time) {
        Some(subsec) => send_operation(env, result, c"+", subsec),
        None => Ok(result),
    }
}

fn time_to_s(time: Value) -> RubyResult<Value> {
    if time_state(time).time.gmtoff != 0 {
        format_literal(time, c"%Y-%m-%d %H:%M:%S %z")
    } else {
        format_literal(time, c"%Y-%m-%d %H:%M:%S UTC")
    }
}

fn time_strftime(env: crate::env::EnvRef, time: Value, format: Value) -> RubyResult<Value> {
    let format = coerce_value(env, format, ValueConversion::String)?;
    let bytes_copy = string_bytes(format);
    let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
    let encoding = crate::string_object::string_encoding(format.to_bits() as *mut c_void);
    let _lock = crate::gc::GcLock::new();
    let state = time_state(time);
    let zone: Option<&[u8]> = match state.mode {
        UTC => Some(b"UTC"),
        FIXED_OFFSET => Some(b""),
        _ => None,
    };
    // libc may derive %s using the process timezone. A Time already stores
    // the epoch seconds independently of the timezone used for display.
    let seconds = if bytes.windows(2).any(|directive| directive == b"%s") {
        Some(string_bytes(crate::integer_methods::format_integer(env, state.integer, 10)?))
    } else {
        None
    };
    format_time(&state.time, bytes, length, encoding, zone, seconds.as_deref())
}

fn optional(args: &MethodArgs, index: usize) -> Option<Value> {
    if index < args.len() {
        Some(args.get(index))
    } else {
        None
    }
}

rust_method!(nat_rust_time_at, |env, class, args, keywords, _| time_at(env, class, args, keywords));
rust_method!(nat_rust_time_local, |env, class, args, _, _| time_local(env, class, args));
rust_method!(nat_rust_time_new, |env, class, args, keywords, _| time_new(env, class, args, keywords));
rust_method!(nat_rust_time_now, |env, class, _, keywords, _| time_now(env, class, keywords));
rust_method!(nat_rust_time_utc, |env, class, args, _, _| time_utc(env, class, args));
rust_method!(nat_rust_time_add, |env, time, args, _, _| time_add(env, time, args.get(0)));
rust_method!(nat_rust_time_minus, |env, time, args, _, _| time_minus(env, time, args.get(0)));
rust_method!(nat_rust_time_cmp, |env, time, args, _, _| time_cmp(env, time, args.get(0)));
rust_method!(nat_rust_time_asctime, |_, time, _, _, _| format_literal(time, c"%a %b %e %T %Y"));
rust_method!(nat_rust_time_eql, |env, time, args, _, _| time_eql(env, time, args.get(0)).map(Value::from_bool));
rust_method!(nat_rust_time_getutc, |env, time, _, _, _| to_utc(env, time));
rust_method!(nat_rust_time_gmtime, |env, time, _, _, _| time_gmtime(env, time));
rust_method!(nat_rust_time_localtime, |env, time, args, _, _| time_localtime(env, time, optional(&args, 0)));
rust_method!(nat_rust_time_utc_offset, |_, time, _, _, _| Ok(Value::from_fixnum(time_state(time).time.gmtoff as i64)));
rust_method!(nat_rust_time_isdst, |_, time, _, _, _| Ok(Value::from_bool(time_state(time).time.isdst > 0)));
rust_method!(nat_rust_time_hour, |_, time, _, _, _| Ok(field(time_state(time).time.hour)));
rust_method!(nat_rust_time_inspect, |env, time, _, _, _| time_inspect(env, time));
rust_method!(nat_rust_time_mday, |_, time, _, _, _| Ok(field(time_state(time).time.mday)));
rust_method!(nat_rust_time_min, |_, time, _, _, _| Ok(field(time_state(time).time.min)));
rust_method!(nat_rust_time_month, |_, time, _, _, _| Ok(field(time_state(time).time.mon.wrapping_add(1))));
rust_method!(nat_rust_time_nsec, |env, time, _, _, _| scaled_subsec(env, time, 1_000_000_000));
rust_method!(nat_rust_time_sec, |_, time, _, _, _| Ok(field(time_state(time).time.sec)));
rust_method!(nat_rust_time_strftime, |env, time, args, _, _| time_strftime(env, time, args.get(0)));
rust_method!(nat_rust_time_subsec, |_, time, _, _, _| Ok(subsec_or_zero(time)));
rust_method!(nat_rust_time_to_a, |env, time, _, _, _| time_to_a(env, time));
rust_method!(nat_rust_time_to_f, |env, time, _, _, _| time_to_f(env, time));
rust_method!(nat_rust_time_to_i, |_, time, _, _, _| Ok(time_state(time).integer));
rust_method!(nat_rust_time_to_r, |env, time, _, _, _| to_r(env, time));
rust_method!(nat_rust_time_to_s, |_, time, _, _, _| time_to_s(time));
rust_method!(nat_rust_time_usec, |env, time, _, _, _| scaled_subsec(env, time, 1_000_000));
rust_method!(nat_rust_time_utc_p, |_, time, _, _, _| Ok(Value::from_bool(time_state(time).mode == UTC)));
rust_method!(nat_rust_time_wday, |_, time, _, _, _| Ok(field(time_state(time).time.wday)));
rust_method!(nat_rust_time_yday, |_, time, _, _, _| Ok(field(time_state(time).time.yday.wrapping_add(1))));
rust_method!(nat_rust_time_year, |_, time, _, _, _| Ok(field(time_state(time).time.year.wrapping_add(1900))));
rust_method!(nat_rust_time_zone, |_, time, _, _, _| time_zone(time));

fn date_strftime(env: crate::env::EnvRef, date: Value, args: crate::rust_call::CallArgs) -> RubyResult<Value> {
    let format = args.get(0);
    if !crate::object::is_string(format) {
        return crate::implicit_conversion_error(env, format, c"String");
    }
    let field = |name: &core::ffi::CStr| -> RubyResult<c_int> {
        let ivar = crate::value::intern_method_name(name)?;
        let value = crate::send_with_arguments(env, date, c"instance_variable_get", &[ivar])?;
        let value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer)?;
        Ok(value.as_fixnum().unwrap_or(0) as c_int)
    };
    let mut time = Tm::zeroed();
    time.year = field(c"@year")?.wrapping_sub(1900);
    time.mon = field(c"@month")?.wrapping_sub(1);
    time.mday = field(c"@mday")?;
    let day = |method: &core::ffi::CStr| -> RubyResult<c_int> {
        Ok(crate::send_with_arguments(env, date, method, &[])?.as_fixnum().unwrap_or(0) as c_int)
    };
    time.wday = day(c"wday")?;
    time.yday = day(c"yday")?.wrapping_sub(1);
    let pointer = format.to_bits() as *mut c_void;
    let encoding = crate::encoding::nat_rust_value_encoding(env, format);
    let span_copy = crate::string_object::string_to_vec(pointer);
    format_time(&time, &span_copy, span_copy.len(), encoding, None, None)
}

crate::rust_call::rust_call!(nat_rust_date_strftime, date_strftime);

fn time_exact_number_error(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::ClassOf(value), Part::Text(b" into an exact number")]);
    outcome
}

#[repr(C)]
struct TimeObject {
    base: crate::object::RObject,
    state: TimeState,
}

const _: () = assert!(core::mem::offset_of!(TimeObject, state) == 48);
const _: () = assert!(core::mem::size_of::<TimeObject>() == 48 + core::mem::size_of::<TimeState>());
const TIME_SIZE: usize = core::mem::size_of::<TimeObject>();

unsafe impl crate::object::ObjectType for TimeObject {
    const TYPE: core::ffi::c_int = crate::object::TIME;
}

/// Time.allocate.
///
pub(crate) fn construct_time(klass: Value) -> RubyResult<Value> {
    allocate(klass)
}

/// A copy of a Time with its own copy of the zone name, for dup and clone.
pub(crate) fn copy_time(_: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let cell = crate::object::allocate_object(core::ptr::null_mut(), crate::object::TIME, TIME_SIZE)?;
        let copy = Value::from_bits(cell as u64);
        {
            crate::object::copy_object_header(Value::from_bits(cell as u64), source);
        }
        let _lock = crate::gc::GcLock::new();
        let mut state = time_state(source);
        if !state.zone.is_null() {
            state.zone = unsafe { strdup(state.zone) };
            state.time.zone = state.zone;
        }
        set_time_state(copy, state);
        Ok(copy)
    })();
    outcome
}

/// # Safety
///
/// `object` is a live Time cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let state = time_state(Value::from_bits(object as u64));
    unsafe { crate::nat_rust_visit_value(visitor, state.integer) };
    unsafe { crate::nat_rust_visit_value(visitor, state.subsec) };
    unsafe { crate::nat_rust_visit_value(visitor, state.zone_object) };
}

/// # Safety
///
/// `object` is a Time cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { free(time_state(Value::from_bits(object as u64)).zone.cast()) };
}
