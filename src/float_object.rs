use crate::{box_complex, box_rational, coerce_operands, integer_methods::{integer_float, round_decimal_fraction, DecimalRounding, BINARY_SCALES}, send_operation, array_object::array_pair, nat_rust_string_create, read_value_outcome, write_value_outcome, zero_division, NumericComparison, RubyResult, Status, Value};
use core::cmp::Ordering;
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

#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum FloatOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl FloatOperation {
    fn method(&self) -> &'static CStr {
        match self {
            Self::Add => c"+",
            Self::Subtract => c"-",
            Self::Multiply => c"*",
            Self::Divide => c"/",
        }
    }

    pub(crate) fn calculate(&self, left: f64, right: f64) -> f64 {
        match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => left / right,
        }
    }
}

// A Float is an object header followed by its f64. Rust lays the object out
// itself; there's no C++ class.
const FLOAT_VALUE_OFFSET: usize = 48;
const FLOAT_SIZE: usize = FLOAT_VALUE_OFFSET + core::mem::size_of::<f64>();

fn float_slot(value: Value) -> *mut f64 {
    (value.to_bits() as *mut u8).wrapping_add(FLOAT_VALUE_OFFSET).cast()
}

fn allocate_float(klass: *mut c_void, number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::FLOAT, FLOAT_SIZE, native_exception)?;
    let float = Value::from_bits(cell as u64);
    unsafe { float_slot(float).write(number) };
    Ok(float)
}

/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_float(number: f64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(box_float(number, native_exception), payload) }
}

/// The number in a Float.
///
/// # Safety
///
/// `value` must be a live Float.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_value(value: Value) -> f64 {
    unsafe { float_slot(value).read() }
}

/// A copy of a Float, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Float and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_float_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let klass = crate::object::real_class(source).to_bits() as *mut c_void;
    let number = unsafe { float_slot(source).read() };
    unsafe { crate::write_value_outcome(allocate_float(klass, number, native_exception), payload) }
}

fn read_float(value: Value, number: &mut f64) -> bool {
    if unsafe { crate::object::nat_rust_value_type(value) } != crate::object::FLOAT {
        return false;
    }
    *number = unsafe { float_slot(value).read() };
    true
}

extern "C" {
}

pub(crate) fn box_float(number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    allocate_float(unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Float) }, number, native_exception)
}

pub(crate) fn float_operand(value: Value) -> Option<f64> {
    let mut number = 0.0;
    read_float(value, &mut number).then_some(number)
}

fn float_arithmetic(
    env: *mut c_void, mut left: Value, mut right: Value, operation: FloatOperation, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut right_number = float_operand(right);
    if right_number.is_none() {
        if matches!(operation, FloatOperation::Add) && unsafe { crate::object::is_complex(right) } {
            return send_operation(env, right, operation.method(), left, native_exception);
        }
        coerce_operands(env, &mut left, &mut right, native_exception)?;
        right_number = float_operand(right);
    }

    let Some(left_number) = float_operand(left) else {
        return send_operation(env, left, operation.method(), right, native_exception);
    };
    let Some(right_number) = right_number else {
        let mut detail = 0;
        let status = unsafe { nat_rust_float_operand_type_error(env, right, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    };

    box_float(operation.calculate(left_number, right_number), native_exception)
}

/// # Safety
///
/// Both operands and the environment must remain live through dispatch. The
/// operation must be a valid tag and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_arithmetic(
    env: *mut c_void, left: Value, right: Value, operation: FloatOperation,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_arithmetic(env, left, right, operation, native_exception), payload) }
}

extern "C" {
}

enum NumericOrder {
    Ordered(Option<Ordering>),
    Other,
}

fn numeric_order(left: f64, right: Value, native_exception: *mut c_void) -> RubyResult<NumericOrder> {
    if let Some(number) = float_operand(right) {
        return Ok(NumericOrder::Ordered(left.partial_cmp(&number)));
    }
    if right.as_fixnum().is_some() || unsafe { crate::object::is_integer(right) } {
        return Ok(NumericOrder::Ordered(compare_float_and_integer(left, right, native_exception)?));
    }
    Ok(NumericOrder::Other)
}

// The caller supplies a live Integer, either tagged or heap allocated.
pub(crate) fn compare_float_and_integer(left: f64, right: Value, native_exception: *mut c_void) -> RubyResult<Option<Ordering>> {
    if let Some(integer) = right.as_fixnum() {
        // A saturating cast is sufficient because the fixnum range lies
        // strictly inside i64. If the truncated numbers match, only a
        // fractional part can distinguish them.
        let integral = left as i64;
        let order = match integral.cmp(&integer) {
            Ordering::Equal => left.partial_cmp(&(integral as f64)),
            order if !left.is_nan() => Some(order),
            _ => None,
        };
        return Ok(order);
    }
    if !left.is_finite() {
        return Ok(left.partial_cmp(&0.0));
    }
    let _ = native_exception;
    Ok(Some(crate::bignum::compare_float(left, right).cmp(&0)))
}

fn compare_float(
    env: *mut c_void, mut left: Value, mut right: Value, comparison: NumericComparison, native_exception: *mut c_void,
) -> RubyResult<Value> {
    // Native callers and the Ruby binding supply a Float receiver.
    let Some(number) = float_operand(left) else { unsafe { abort() } };
    if matches!(comparison, NumericComparison::Eql) {
        let order = float_operand(right).and_then(|other| number.partial_cmp(&other));
        return Ok(comparison.result(order));
    }
    if matches!(comparison, NumericComparison::Order) && number.is_nan() {
        return Ok(Value::NIL);
    }
    if let NumericOrder::Ordered(order) = numeric_order(number, right, native_exception)? {
        return Ok(comparison.result(order));
    }

    if matches!(comparison, NumericComparison::Equal) {
        let result = send_operation(env, right, comparison.method(), left, native_exception)?;
        return Ok(Value::from_bool(result.is_truthy()));
    }
    if matches!(comparison, NumericComparison::Order) && number.is_infinite() {
        let mut found = false;
        let mut detail = 0;
        let status = unsafe { nat_rust_call_infinite_predicate(env, right, &mut found, native_exception, &mut detail) };
        let result = read_value_outcome(status, detail)?;
        if found {
            let sign = if number.is_sign_negative() { -1 } else { 1 };
            let equal = send_operation(env, result, c"==", Value::from_fixnum(sign), native_exception)?;
            return Ok(Value::from_fixnum(if equal.is_truthy() { 0 } else { sign }));
        }
    }

    coerce_operands(env, &mut left, &mut right, native_exception)?;
    let Some(number) = float_operand(left) else {
        return send_operation(env, left, comparison.method(), right, native_exception);
    };
    if let NumericOrder::Ordered(order) = numeric_order(number, right, native_exception)? {
        return Ok(comparison.result(order));
    }
    if matches!(comparison, NumericComparison::Order) {
        return Ok(Value::NIL);
    }

    let mut detail = 0;
    let status = unsafe { float_comparison_error(env, right, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The receiver must be a live Float. The environment and right operand must
/// stay live through dispatch. The tag must be valid and the slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_float(
    env: *mut c_void, left: Value, right: Value, comparison: NumericComparison,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(compare_float(env, left, right, comparison, native_exception), payload) }
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum FloatUnary {
    Identity,
    Negate,
    Absolute,
    Argument,
    Next,
    Previous,
    Finite,
    Infinite,
    Nan,
    Negative,
    Positive,
    Zero,
    ToInteger,
    ToRational,
    Numerator,
    Denominator,
}

extern "C" {
}

pub(crate) fn float_to_integer(env: *mut c_void, number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    // The signed fixnum range is [-2^62, 2^62). Use a strict upper bound
    // because converting the greatest fixnum to f64 rounds it up to 2^62.
    const FIXNUM_BOUND: f64 = (1u64 << 62) as f64;
    if number >= -FIXNUM_BOUND && number < FIXNUM_BOUND {
        return Ok(Value::from_fixnum(number as i64));
    }

    let Some(fraction) = BinaryFraction::from_float(number) else {
        return float_domain_error(env, number, native_exception);
    };

    // At these magnitudes every finite f64 represents an integer.
    fraction.numerator(native_exception)
}

pub(crate) fn float_domain_error(env: *mut c_void, number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    let Some(text) = special_float_text(number, FloatFormat::Display) else { unsafe { abort() } };
    let mut detail = 0;
    let status = unsafe { float_domain_error_status(env, text.as_ptr(), native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn float_unary(
    env: *mut c_void, receiver: Value, operation: FloatUnary, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some(number) = float_operand(receiver) else { unsafe { abort() } };
    match operation {
        FloatUnary::Identity => Ok(receiver),
        FloatUnary::Negate => box_float(-number, native_exception),
        FloatUnary::Absolute => box_float(number.abs(), native_exception),
        FloatUnary::Next => box_float(number.next_up(), native_exception),
        FloatUnary::Previous => box_float(number.next_down(), native_exception),
        FloatUnary::Finite => Ok(Value::from_bool(number.is_finite())),
        FloatUnary::Infinite => {
            let result = if number.is_infinite() {
                Value::from_fixnum(if number.is_sign_negative() { -1 } else { 1 })
            } else {
                Value::NIL
            };
            Ok(result)
        }
        FloatUnary::Nan => Ok(Value::from_bool(number.is_nan())),
        FloatUnary::Negative => Ok(Value::from_bool(number < 0.0)),
        FloatUnary::Positive => Ok(Value::from_bool(number > 0.0)),
        FloatUnary::Zero => Ok(Value::from_bool(number == 0.0)),
        FloatUnary::ToInteger => float_to_integer(env, number, native_exception),
        FloatUnary::ToRational => float_to_rational(env, number, native_exception),
        FloatUnary::Numerator => match BinaryFraction::from_float(number) {
            Some(fraction) => fraction.numerator(native_exception),
            None => Ok(receiver),
        },
        FloatUnary::Denominator => match BinaryFraction::from_float(number) {
            Some(fraction) => fraction.denominator(native_exception),
            None => Ok(Value::from_fixnum(1)),
        },
        FloatUnary::Argument => {
            if number.is_nan() {
                return Ok(receiver);
            }
            if !number.is_sign_negative() {
                return Ok(Value::from_fixnum(0));
            }

            let mut detail = 0;
            let status = unsafe { nat_rust_float_argument_pi(native_exception, &mut detail) };
            read_value_outcome(status, detail)
        }
    }
}

/// # Safety
///
/// The environment and Float receiver must remain live. The operation must
/// be a valid tag and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_unary(
    env: *mut c_void, receiver: Value, operation: FloatUnary, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_unary(env, receiver, operation, native_exception), payload) }
}

/// # Safety
///
/// The environment must be live and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_to_integer(
    env: *mut c_void, number: f64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_to_integer(env, number, native_exception), payload) }
}

extern "C" {
}

// The exact value is significand * 2^exponent. When the exponent is
// negative, an odd significand makes the resulting fraction reduced.
pub(crate) struct BinaryFraction {
    pub(crate) significand: i64,
    pub(crate) exponent: i32,
}

impl BinaryFraction {
    pub(crate) fn from_float(number: f64) -> Option<Self> {
        if !number.is_finite() {
            return None;
        }
        let bits = number.to_bits();
        let mut significand = bits & ((1u64 << 52) - 1);
        let exponent_field = ((bits >> 52) & 0x7ff) as i32;
        let mut exponent = if exponent_field == 0 {
            if significand == 0 {
                return Some(Self { significand: 0, exponent: 0 });
            }
            -1074
        } else {
            significand |= 1u64 << 52;
            exponent_field.wrapping_sub(1075)
        };

        if exponent < 0 {
            let cancel = significand.trailing_zeros().min(exponent.unsigned_abs());
            let Some(&factor) = BINARY_SCALES.get(cancel as usize) else { unsafe { abort() } };
            let Some(reduced) = significand.checked_div(factor) else { unsafe { abort() } };
            significand = reduced;
            exponent = exponent.wrapping_add(cancel as i32);
        }
        let significand = significand as i64;
        let significand = if number.is_sign_negative() { significand.wrapping_neg() } else { significand };
        Some(Self { significand, exponent })
    }

    fn numerator(self, native_exception: *mut c_void) -> RubyResult<Value> {
        box_shifted_integer(self.significand, self.exponent.max(0) as u32, native_exception)
    }

    fn denominator(&self, native_exception: *mut c_void) -> RubyResult<Value> {
        box_shifted_integer(1, self.exponent.wrapping_neg().max(0) as u32, native_exception)
    }
}

fn box_shifted_integer(significand: i64, shift: u32, native_exception: *mut c_void) -> RubyResult<Value> {
    if let Some(&factor) = BINARY_SCALES.get(shift as usize) {
        const FIXNUM_BOUND: i128 = 1i128 << 62;
        let value = i128::from(significand).wrapping_mul(i128::from(factor));
        if value >= -FIXNUM_BOUND && value < FIXNUM_BOUND {
            return Ok(Value::from_fixnum(value as i64));
        }
    }
    let _ = native_exception;
    Ok(crate::bignum::Owned::from_i64(significand).shifted_left(u64::from(shift)).into_value())
}

pub(crate) fn float_to_rational(env: *mut c_void, number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    let Some(fraction) = BinaryFraction::from_float(number) else {
        return float_domain_error(env, number, native_exception);
    };
    let denominator = fraction.denominator(native_exception)?;
    let numerator = fraction.numerator(native_exception)?;
    box_rational(numerator, denominator, native_exception)
}

/// # Safety
///
/// The environment must be live and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_to_rational(
    env: *mut c_void, number: f64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_to_rational(env, number, native_exception), payload) }
}

extern "C" {
    fn round(number: f64) -> f64;
}

fn numeric_float(value: Value) -> Option<f64> {
    integer_float(value).or_else(|| float_operand(value))
}

fn float_modulo(
    env: *mut c_void, mut left: Value, mut right: Value, with_quotient: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let divisor = numeric_float(right);
    if divisor.is_none() {
        coerce_operands(env, &mut left, &mut right, native_exception)?;
    }
    let method = if with_quotient { c"divmod" } else { c"%" };
    let Some(dividend) = float_operand(left) else {
        return send_operation(env, left, method, right, native_exception);
    };
    let divisor = match divisor {
        Some(number) => Some(number),
        None => numeric_float(right),
    };
    let Some(divisor) = divisor else {
        let mut detail = 0;
        let status = unsafe { float_cannot_coerce(env, right, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    };
    float_divmod_numbers(env, dividend, divisor, with_quotient, native_exception)
}

pub(crate) fn float_divmod_numbers(
    env: *mut c_void, dividend: f64, divisor: f64, with_quotient: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if divisor == 0.0 {
        return zero_division(env, native_exception);
    }

    let raw_remainder = dividend % divisor;
    // MRI tests the product, which can underflow to signed zero.
    let adjust = raw_remainder * divisor < 0.0;
    let remainder = if adjust { raw_remainder + divisor } else { raw_remainder };
    if !with_quotient {
        return box_float(remainder, native_exception);
    }

    if dividend.is_infinite() && divisor.is_finite() {
        return float_domain_error(env, dividend, native_exception);
    }
    // Subtract the unadjusted remainder before dividing. This recovers
    // the integral quotient even if direct division rounded across it.
    let quotient = if raw_remainder == 0.0 { dividend / divisor } else { (dividend - raw_remainder) / divisor };
    let quotient = if adjust { quotient - 1.0 } else { quotient };
    let integral = float_to_integer(env, unsafe { round(quotient) }, native_exception)?;
    let remainder = box_float(remainder, native_exception)?;
    array_pair(integral, remainder, native_exception)
}

/// # Safety
///
/// The receiver, divisor, and environment must stay live through dispatch.
/// The caller supplies both writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_modulo(
    env: *mut c_void, left: Value, right: Value, with_quotient: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_modulo(env, left, right, with_quotient, native_exception), payload) }
}

extern "C" {
    fn pow(base: f64, exponent: f64) -> f64;
    fn sin(angle: f64) -> f64;
    fn cos(angle: f64) -> f64;
}

fn complex_power(base: f64, exponent: f64) -> (f64, f64) {
    if exponent.is_nan() {
        return (f64::NAN, f64::NAN);
    }

    let magnitude = unsafe { pow(-base, exponent) };
    // The principal argument of a negative real is pi. Reduce the exponent
    // before multiplying by pi to retain the phase for large values.
    let turn = exponent.abs() % 2.0;
    let second_half = turn >= 1.0;
    let half = if second_half { turn - 1.0 } else { turn };
    let reflected = half > 0.5;
    let quarter = if reflected { 1.0 - half } else { half };

    let (real, imaginary) = if quarter == 0.5 {
        (0.0, magnitude)
    } else {
        let (cosine, sine) = if quarter == 0.25 {
            (core::f64::consts::FRAC_1_SQRT_2, core::f64::consts::FRAC_1_SQRT_2)
        } else if quarter > 0.25 {
            let angle = (0.5 - quarter) * core::f64::consts::PI;
            (unsafe { sin(angle) }, unsafe { cos(angle) })
        } else {
            let angle = quarter * core::f64::consts::PI;
            (unsafe { cos(angle) }, unsafe { sin(angle) })
        };
        let real = magnitude * cosine;
        (if second_half != reflected { -real } else { real }, magnitude * sine)
    };
    (real, if exponent.is_sign_negative() != second_half { -imaginary } else { imaginary })
}

fn float_power(
    env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let exponent = numeric_float(right);
    if exponent.is_none() {
        coerce_operands(env, &mut left, &mut right, native_exception)?;
    }
    let Some(base) = float_operand(left) else {
        return send_operation(env, left, c"**", right, native_exception);
    };
    let exponent = match exponent {
        Some(value) => Some(value),
        None => numeric_float(right),
    };
    let Some(exponent) = exponent else {
        let mut detail = 0;
        let status = unsafe { float_cannot_coerce(env, right, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    };

    float_power_numbers(base, exponent, native_exception)
}

pub(crate) fn float_power_numbers(base: f64, exponent: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    if base < 0.0 && (exponent.is_nan() || (exponent.is_finite() && exponent % 1.0 != 0.0)) {
        let (real, imaginary) = complex_power(base, exponent);
        let real = box_float(real, native_exception)?;
        let imaginary = box_float(imaginary, native_exception)?;
        return box_complex(real, imaginary, native_exception);
    }
    box_float(unsafe { pow(base, exponent) }, native_exception)
}

/// # Safety
///
/// Both operands and the environment must remain live through Ruby dispatch.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_power(
    env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_power(env, left, right, native_exception), payload) }
}

fn float_coerce(
    env: *mut c_void, receiver: Value, argument: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let other = crate::kernel_module::kernel_float(env, argument, true, native_exception)?;
    array_pair(other, receiver, native_exception)
}

/// # Safety
///
/// Both values and the environment must remain live through Ruby conversion.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_coerce(
    env: *mut c_void, receiver: Value, argument: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_coerce(env, receiver, argument, native_exception), payload) }
}

extern "C" {
    fn floor(number: f64) -> f64;
    fn ceil(number: f64) -> f64;
    fn frexp(number: f64, exponent: *mut c_int) -> f64;
}

impl DecimalRounding {
    fn scaled(self, number: f64, scale: f64) -> f64 {
        match self {
            Self::Floor => {
                let lower = unsafe { floor(number * scale) };
                let upper = (lower + 1.0) / scale;
                if upper > number { lower / scale } else { upper }
            },
            Self::Ceil => (unsafe { ceil(number * scale) }) / scale,
            Self::Truncate => unsafe { abort() }, // Converted to Floor or Ceil by the caller.
            _ => {
                let magnitude = number.abs();
                let rounded = match self {
                    Self::HalfEven => {
                        let whole = unsafe { floor(magnitude) };
                        let fraction = (magnitude - whole) * scale;
                        let base = whole * scale;
                        let lower = unsafe { floor(fraction) };
                        let distance = fraction - lower;
                        let candidate = base + lower;
                        let increment = if distance > 0.5 {
                            1.0
                        } else if distance == 0.5 || (candidate + 0.5) / scale <= magnitude {
                            candidate % 2.0
                        } else {
                            0.0
                        };
                        base + (lower + increment)
                    },
                    Self::HalfDown => {
                        let nearest = unsafe { round(magnitude * scale) };
                        if (nearest - 0.5) / scale >= magnitude { nearest - 1.0 } else { nearest }
                    },
                    _ => {
                        let nearest = unsafe { round(magnitude * scale) };
                        if scale != 1.0 && (nearest + 0.5) / scale <= magnitude { nearest + 1.0 } else { nearest }
                    },
                };
                (rounded / scale).copysign(number)
            },
        }
    }

    fn decimal(
        self, env: *mut c_void, numerator: Value, denominator: Value, precision: c_int, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        let coefficient = round_decimal_fraction(env, numerator, denominator, precision, self, native_exception)?;
        if precision < 0 {
            return Ok(coefficient);
        }
        box_float(crate::bignum::decimal_float(coefficient, precision as u32), native_exception)
    }
}

fn float_rounding(
    env: *mut c_void, receiver: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some(number) = float_operand(receiver) else { unsafe { abort() } };
    if number == 0.0 {
        return Ok(if precision > 0 { receiver } else { Value::from_fixnum(0) });
    }
    let mode = match mode {
        DecimalRounding::Truncate if number.is_sign_negative() => DecimalRounding::Ceil,
        DecimalRounding::Truncate => DecimalRounding::Floor,
        mode => mode,
    };
    if !number.is_finite() {
        if precision == 0 && matches!(mode, DecimalRounding::HalfEven) {
            return float_domain_error(env, f64::NAN, native_exception);
        }
        return if precision > 0 && (mode.nearest() || !(15..18).contains(&precision)) {
            Ok(receiver)
        } else {
            float_domain_error(env, number, native_exception)
        };
    }
    if precision <= 0 {
        let integral = if precision == 0 || !mode.nearest() { mode.scaled(number, 1.0) } else { number };
        if precision == 0 {
            return float_to_integer(env, integral, native_exception);
        }
        if precision < -309 && (mode.nearest() || matches!(mode, DecimalRounding::Floor) == (number > 0.0)) {
            return Ok(Value::from_fixnum(0));
        }
        let numerator = float_to_integer(env, integral, native_exception)?;
        return mode.decimal(env, numerator, Value::from_fixnum(1), precision, native_exception);
    }

    let mut binary_exponent = 0;
    unsafe { frexp(number, &mut binary_exponent) };
    let exponent_magnitude = binary_exponent.unsigned_abs();
    let decimal_lower_bound = if binary_exponent > 0 {
        (exponent_magnitude / 4) as i32
    } else {
        ((exponent_magnitude / 3) as i32).wrapping_neg().wrapping_sub(1)
    };
    if precision >= 324 || precision >= 17i32.wrapping_sub(decimal_lower_bound) {
        return Ok(receiver);
    }
    if binary_exponent < 0 && (precision as u32) < exponent_magnitude / 4
        && (mode.nearest() || matches!(mode, DecimalRounding::Floor) == (number > 0.0))
    {
        return box_float(0.0, native_exception);
    }
    if precision < 15 {
        let scale = unsafe { pow(10.0, f64::from(precision)) };
        return box_float(mode.scaled(number, scale), native_exception);
    }
    let Some(fraction) = BinaryFraction::from_float(number) else { unsafe { abort() } };
    let denominator = fraction.denominator(native_exception)?;
    mode.decimal(env, fraction.numerator(native_exception)?, denominator, precision, native_exception)
}

/// # Safety
///
/// The caller keeps the environment and receiver live and supplies a valid
/// mode and both writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_float_rounding(
    env: *mut c_void, receiver: Value, precision: c_int, mode: DecimalRounding,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_rounding(env, receiver, precision, mode, native_exception), payload) }
}

extern "C" {
    fn nat_rust_rounding_mode(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_rounding_precision(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn float_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn float_binary(env: *mut c_void, float: Value, other: Value, operation: FloatOperation, ne: *mut c_void) -> RubyResult<Value> {
    float_outcome(|payload| unsafe { nat_rust_float_arithmetic(env, float, other, operation, ne, payload) })
}

fn float_compare(env: *mut c_void, float: Value, other: Value, comparison: NumericComparison, ne: *mut c_void) -> RubyResult<Value> {
    float_outcome(|payload| unsafe { nat_rust_compare_float(env, float, other, comparison, ne, payload) })
}

fn unary_method(env: *mut c_void, float: Value, operation: FloatUnary, ne: *mut c_void) -> RubyResult<Value> {
    float_outcome(|payload| unsafe { nat_rust_float_unary(env, float, operation, ne, payload) })
}

fn precision_of(env: *mut c_void, args: &crate::rust_method::MethodArgs, ne: *mut c_void) -> RubyResult<c_int> {
    if args.len() == 0 {
        return Ok(0);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_rounding_precision(env, args.get(0), ne, &mut detail) };
    Ok(crate::read_outcome(status, detail)? as i64 as c_int)
}

fn directed(env: *mut c_void, float: Value, args: &crate::rust_method::MethodArgs, mode: DecimalRounding, ne: *mut c_void) -> RubyResult<Value> {
    let precision = precision_of(env, args, ne)?;
    float_outcome(|payload| unsafe { nat_rust_float_rounding(env, float, precision, mode, ne, payload) })
}

crate::rust_method::rust_method!(nat_rust_float_add, |env, f, args, _, _, ne| float_binary(env, f, args.get(0), FloatOperation::Add, ne));
crate::rust_method::rust_method!(nat_rust_float_sub, |env, f, args, _, _, ne| float_binary(env, f, args.get(0), FloatOperation::Subtract, ne));
crate::rust_method::rust_method!(nat_rust_float_mul, |env, f, args, _, _, ne| float_binary(env, f, args.get(0), FloatOperation::Multiply, ne));
crate::rust_method::rust_method!(nat_rust_float_div, |env, f, args, _, _, ne| float_binary(env, f, args.get(0), FloatOperation::Divide, ne));
crate::rust_method::rust_method!(nat_rust_float_mod, |env, f, args, _, _, ne| {
    float_outcome(|payload| unsafe { nat_rust_float_modulo(env, f, args.get(0), false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_float_divmod, |env, f, args, _, _, ne| {
    float_outcome(|payload| unsafe { nat_rust_float_modulo(env, f, args.get(0), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_float_pow, |env, f, args, _, _, ne| {
    float_outcome(|payload| unsafe { nat_rust_float_power(env, f, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_float_coerce_method, |env, f, args, _, _, ne| {
    float_outcome(|payload| unsafe { nat_rust_float_coerce(env, f, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_float_eq, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::Equal, ne));
crate::rust_method::rust_method!(nat_rust_float_eql, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::Eql, ne));
crate::rust_method::rust_method!(nat_rust_float_cmp, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::Order, ne));
crate::rust_method::rust_method!(nat_rust_float_lt, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::Less, ne));
crate::rust_method::rust_method!(nat_rust_float_lte, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::LessOrEqual, ne));
crate::rust_method::rust_method!(nat_rust_float_gt, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::Greater, ne));
crate::rust_method::rust_method!(nat_rust_float_gte, |env, f, args, _, _, ne| float_compare(env, f, args.get(0), NumericComparison::GreaterOrEqual, ne));
crate::rust_method::rust_method!(nat_rust_float_identity, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Identity, ne));
crate::rust_method::rust_method!(nat_rust_float_negate, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Negate, ne));
crate::rust_method::rust_method!(nat_rust_float_abs, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Absolute, ne));
crate::rust_method::rust_method!(nat_rust_float_arg, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Argument, ne));
crate::rust_method::rust_method!(nat_rust_float_next_float, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Next, ne));
crate::rust_method::rust_method!(nat_rust_float_prev_float, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Previous, ne));
crate::rust_method::rust_method!(nat_rust_float_finite_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Finite, ne));
crate::rust_method::rust_method!(nat_rust_float_infinite_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Infinite, ne));
crate::rust_method::rust_method!(nat_rust_float_nan_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Nan, ne));
crate::rust_method::rust_method!(nat_rust_float_negative_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Negative, ne));
crate::rust_method::rust_method!(nat_rust_float_positive_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Positive, ne));
crate::rust_method::rust_method!(nat_rust_float_zero_p, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Zero, ne));
crate::rust_method::rust_method!(nat_rust_float_to_i, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::ToInteger, ne));
crate::rust_method::rust_method!(nat_rust_float_to_r, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::ToRational, ne));
crate::rust_method::rust_method!(nat_rust_float_numerator, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Numerator, ne));
crate::rust_method::rust_method!(nat_rust_float_denominator, |env, f, _, _, _, ne| unary_method(env, f, FloatUnary::Denominator, ne));
crate::rust_method::rust_method!(nat_rust_float_floor, |env, f, args, _, _, ne| directed(env, f, &args, DecimalRounding::Floor, ne));
crate::rust_method::rust_method!(nat_rust_float_ceil, |env, f, args, _, _, ne| directed(env, f, &args, DecimalRounding::Ceil, ne));
crate::rust_method::rust_method!(nat_rust_float_truncate, |env, f, args, _, _, ne| directed(env, f, &args, DecimalRounding::Truncate, ne));
crate::rust_method::rust_method!(nat_rust_float_round, |env, f, args, keywords, _, ne| {
    let precision = precision_of(env, &args, ne)?;
    let half = keywords.get(0).unwrap_or(Value::NIL);
    let mut detail = 0;
    let status = unsafe { nat_rust_rounding_mode(env, half, ne, &mut detail) };
    let mode = match crate::read_outcome(status, detail)? {
        4 => DecimalRounding::HalfDown,
        5 => DecimalRounding::HalfEven,
        _ => DecimalRounding::HalfUp,
    };
    float_outcome(|payload| unsafe { nat_rust_float_rounding(env, f, precision, mode, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_float_to_s, |_, f, _, _, _, ne| {
    let mut number = 0.0;
    read_float(f, &mut number);
    format_float(number, FloatFormat::Display, ne)
});

fn marshal_float_string(_: *mut c_void, _: Value, args: crate::rust_call::CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    format_float(float_operand(args.get(0)).unwrap_or(0.0), FloatFormat::Marshal, ne)
}

crate::rust_call::rust_call!(nat_rust_marshal_float_string, marshal_float_string);

fn format_double(env: *mut c_void, _: Value, args: crate::rust_call::CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    extern "C" {
        fn snprintf(buffer: *mut core::ffi::c_char, size: usize, format: *const core::ffi::c_char, ...) -> core::ffi::c_int;
        fn strlen(text: *const core::ffi::c_char) -> usize;
        fn nat_rust_undump_utf8_encoding() -> *mut c_void;
    }
    let format = unsafe { crate::string_object::string_bytes_address(args.get(0).to_bits() as *mut c_void) }.cast::<core::ffi::c_char>();
    let mut number = float_operand(args.get(1)).unwrap_or(0.0);
    let mut buffer = [0 as core::ffi::c_char; 100];
    let mut written = unsafe { snprintf(buffer.as_mut_ptr(), buffer.len(), format, number) };
    if written > 0 && number.is_nan() {
        let length = unsafe { strlen(buffer.as_ptr()) };
        let mut negative = false;
        let mut index: usize = 0;
        let byte = |offset: usize| buffer.get(offset).copied().unwrap_or(0) as u8 | 0x20;
        while index.wrapping_add(4) <= length {
            let dash = buffer.get(index).copied().unwrap_or(0) as u8 == b'-';
            if dash && byte(index.wrapping_add(1)) == b'n' && byte(index.wrapping_add(2)) == b'a' && byte(index.wrapping_add(3)) == b'n' {
                negative = true;
                break;
            }
            index = index.wrapping_add(1);
        }
        if negative {
            // Clear the sign explicitly: multiplying NaN by -1 can preserve it.
            number = f64::from_bits(number.to_bits() & !(1u64 << 63));
            written = unsafe { snprintf(buffer.as_mut_ptr(), buffer.len(), format, number) };
        }
    }
    if written > 0 {
        let length = unsafe { strlen(buffer.as_ptr()) };
        return crate::string_object::string_from_bytes(buffer.as_ptr().cast(), length, unsafe { nat_rust_undump_utf8_encoding() }, ne);
    }
    crate::integer_methods::integer_error(env, c"ArgumentError", c"could not format value", ne)
}

crate::rust_call::rust_call!(nat_rust_format_double, format_double);

unsafe fn float_domain_error_status(env: *mut c_void, text: *const c_char, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"FloatDomainError", &[Part::CPointer(text)], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn float_cannot_coerce(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::DescribeSymbol(value), Part::Text(b" can't be coerced into Float")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn float_comparison_error(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"comparison of Float with "), Part::ClassOf(value), Part::Text(b" failed")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// The operand when it's a Float, else TypeError.
unsafe fn nat_rust_float_operand_type_error(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::FLOAT {
        Ok(value)
    } else if value.is_nil() {
        crate::errors::raise(env, c"TypeError", &[Part::Text(b"no implicit conversion from nil to float")], native_exception)
    } else {
        crate::errors::raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::ClassOf(value), Part::Text(b" into Float")], native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_float_argument_pi(native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::top_level_constant(core::ptr::null_mut(), c"Math", native_exception)
        .and_then(|math| crate::send_with_arguments(core::ptr::null_mut(), math, c"const_get", &[crate::value::intern_method_name(c"PI", native_exception)?], native_exception));
    unsafe { write_value_outcome(outcome, payload) }
}

// receiver.infinite? when it responds to it; `found` says whether it did.
unsafe fn nat_rust_call_infinite_predicate(env: *mut c_void, receiver: Value, found: *mut bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let responds = crate::responds_to(env, receiver, c"infinite?", native_exception)?;
        unsafe { found.write(responds) };
        if responds { crate::send_with_arguments(env, receiver, c"infinite?", &[], native_exception) } else { Ok(Value::NIL) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
