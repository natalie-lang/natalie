use crate::{array_object::nat_rust_array_pair, nat_rust_string_create, read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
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

// Keep the ABI tags in sync with float_object.cpp.
#[repr(u8)]
#[allow(dead_code)]
enum FloatOperation {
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

    fn calculate(&self, left: f64, right: f64) -> f64 {
        match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => left / right,
        }
    }
}

extern "C" {
    fn nat_rust_box_float(number: f64, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_read_float(value: Value, number: *mut f64) -> bool;
    fn nat_rust_value_is_complex(value: Value) -> bool;
    fn nat_rust_coerce_float_operands(
        env: *mut c_void, left: *mut Value, right: *mut Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_send_float_operation(
        env: *mut c_void, left: Value, method: *const c_char, right: Value,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_float_operand_type_error(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

pub(crate) fn box_float(number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_box_float(number, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

pub(crate) fn float_operand(value: Value) -> Option<f64> {
    let mut number = 0.0;
    unsafe { nat_rust_read_float(value, &mut number) }.then_some(number)
}

fn send_operation(
    env: *mut c_void, left: Value, method: &CStr, right: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_send_float_operation(env, left, method.as_ptr(), right, native_exception, &mut detail)
    };
    read_value_outcome(status, detail)
}

fn coerce_operands(
    env: *mut c_void, left: &mut Value, right: &mut Value, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_coerce_float_operands(env, left, right, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn float_arithmetic(
    env: *mut c_void, mut left: Value, mut right: Value, operation: FloatOperation, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut right_number = float_operand(right);
    if right_number.is_none() {
        if matches!(operation, FloatOperation::Add) && unsafe { nat_rust_value_is_complex(right) } {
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

// Keep the ABI tags in sync with float_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum FloatComparison {
    Equal,
    Eql,
    Order,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl FloatComparison {
    fn method(self) -> &'static CStr {
        match self {
            Self::Equal => c"==",
            Self::Eql => c"eql?",
            Self::Order => c"<=>",
            Self::Less => c"<",
            Self::LessOrEqual => c"<=",
            Self::Greater => c">",
            Self::GreaterOrEqual => c">=",
        }
    }

    fn result(self, order: Option<Ordering>) -> Value {
        match self {
            Self::Order => order.map_or(Value::NIL, |order| Value::from_fixnum(order as i64)),
            Self::Equal | Self::Eql => Value::from_bool(order == Some(Ordering::Equal)),
            Self::Less => Value::from_bool(order == Some(Ordering::Less)),
            Self::Greater => Value::from_bool(order == Some(Ordering::Greater)),
            Self::LessOrEqual => Value::from_bool(matches!(order, Some(Ordering::Less | Ordering::Equal))),
            Self::GreaterOrEqual => Value::from_bool(matches!(order, Some(Ordering::Greater | Ordering::Equal))),
        }
    }
}

extern "C" {
    fn nat_rust_value_is_integer(value: Value) -> bool;
    fn nat_rust_compare_float_bignum(
        number: f64, integer: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_call_infinite_predicate(
        env: *mut c_void, receiver: Value, found: *mut bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_float_comparison_error(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

enum NumericOrder {
    Ordered(Option<Ordering>),
    Other,
}

fn numeric_order(left: f64, right: Value, native_exception: *mut c_void) -> RubyResult<NumericOrder> {
    if let Some(number) = float_operand(right) {
        return Ok(NumericOrder::Ordered(left.partial_cmp(&number)));
    }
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
        return Ok(NumericOrder::Ordered(order));
    }
    if !unsafe { nat_rust_value_is_integer(right) } {
        return Ok(NumericOrder::Other);
    }

    if !left.is_finite() {
        return Ok(NumericOrder::Ordered(left.partial_cmp(&0.0)));
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_compare_float_bignum(left, right, native_exception, &mut detail) };
    let order = (read_outcome(status, detail)? as i64).cmp(&0);
    Ok(NumericOrder::Ordered(Some(order)))
}

fn compare_float(
    env: *mut c_void, mut left: Value, mut right: Value, comparison: FloatComparison, native_exception: *mut c_void,
) -> RubyResult<Value> {
    // Native callers and the Ruby binding supply a Float receiver.
    let Some(number) = float_operand(left) else { unsafe { abort() } };
    if matches!(comparison, FloatComparison::Eql) {
        let order = float_operand(right).and_then(|other| number.partial_cmp(&other));
        return Ok(comparison.result(order));
    }
    if matches!(comparison, FloatComparison::Order) && number.is_nan() {
        return Ok(Value::NIL);
    }
    if let NumericOrder::Ordered(order) = numeric_order(number, right, native_exception)? {
        return Ok(comparison.result(order));
    }

    if matches!(comparison, FloatComparison::Equal) {
        let result = send_operation(env, right, comparison.method(), left, native_exception)?;
        return Ok(Value::from_bool(result.is_truthy()));
    }
    if matches!(comparison, FloatComparison::Order) && number.is_infinite() {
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
    if matches!(comparison, FloatComparison::Order) {
        return Ok(Value::NIL);
    }

    let mut detail = 0;
    let status = unsafe { nat_rust_float_comparison_error(env, right, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The receiver must be a live Float. The environment and right operand must
/// stay live through dispatch. The tag must be valid and the slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_float(
    env: *mut c_void, left: Value, right: Value, comparison: FloatComparison,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(compare_float(env, left, right, comparison, native_exception), payload) }
}

// Keep the ABI tags in sync with float_object.cpp.
#[repr(u8)]
#[allow(dead_code)]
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
    fn nat_rust_float_argument_pi(native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_float_domain_error(env: *mut c_void, text: *const c_char, native_exception: *mut c_void, payload: *mut u64) -> Status;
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
    let status = unsafe { nat_rust_float_domain_error(env, text.as_ptr(), native_exception, &mut detail) };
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
    fn nat_rust_box_shifted_float_integer(
        significand: i64, shift: u32, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_box_float_rational(
        numerator: Value, denominator: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

// The exact value is significand * 2^exponent. When the exponent is
// negative, an odd significand makes the resulting fraction reduced.
struct BinaryFraction {
    significand: i64,
    exponent: i32,
}

// Use a table for variable powers of two. The object-only debug build
// cannot link the precondition checks emitted by Rust's variable shifts.
const BINARY_SCALES: [u64; 63] = {
    let mut scales = [1; 63];
    let mut index = 1;
    while index < scales.len() {
        scales[index] = scales[index - 1] << 1;
        index += 1;
    }
    scales
};

impl BinaryFraction {
    fn from_float(number: f64) -> Option<Self> {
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
    let mut detail = 0;
    let status = unsafe { nat_rust_box_shifted_float_integer(significand, shift, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn float_to_rational(env: *mut c_void, number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
    let Some(fraction) = BinaryFraction::from_float(number) else {
        return float_domain_error(env, number, native_exception);
    };
    let denominator = fraction.denominator(native_exception)?;
    let numerator = fraction.numerator(native_exception)?;
    let mut detail = 0;
    let status = unsafe { nat_rust_box_float_rational(numerator, denominator, native_exception, &mut detail) };
    read_value_outcome(status, detail)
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
    fn nat_rust_float_bignum_as_double(value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_float_zero_division(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_float_cannot_coerce(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

pub(crate) fn numeric_float(value: Value, native_exception: *mut c_void) -> RubyResult<Option<f64>> {
    if let Some(integer) = value.as_fixnum() {
        return Ok(Some(integer as f64));
    }
    if let Some(number) = float_operand(value) {
        return Ok(Some(number));
    }
    if !unsafe { nat_rust_value_is_integer(value) } {
        return Ok(None);
    }

    let mut detail = 0;
    let status = unsafe { nat_rust_float_bignum_as_double(value, native_exception, &mut detail) };
    Ok(Some(f64::from_bits(read_outcome(status, detail)?)))
}

fn float_modulo(
    env: *mut c_void, mut left: Value, mut right: Value, with_quotient: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let divisor = numeric_float(right, native_exception)?;
    if divisor.is_none() {
        coerce_operands(env, &mut left, &mut right, native_exception)?;
    }
    let method = if with_quotient { c"divmod" } else { c"%" };
    let Some(dividend) = float_operand(left) else {
        return send_operation(env, left, method, right, native_exception);
    };
    let divisor = match divisor {
        Some(number) => Some(number),
        None => numeric_float(right, native_exception)?,
    };
    let Some(divisor) = divisor else {
        let mut detail = 0;
        let status = unsafe { nat_rust_float_cannot_coerce(env, right, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    };
    if divisor == 0.0 {
        let mut detail = 0;
        let status = unsafe { nat_rust_float_zero_division(env, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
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
    float_pair(integral, remainder, native_exception)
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
    fn nat_rust_box_float_complex(
        real: Value, imaginary: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_float_coerce_conversion(
        env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn float_pair(first: Value, second: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_array_pair(first, second, native_exception, &mut detail) };
    read_value_outcome(status, detail)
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
    let exponent = numeric_float(right, native_exception)?;
    if exponent.is_none() {
        coerce_operands(env, &mut left, &mut right, native_exception)?;
    }
    let Some(base) = float_operand(left) else {
        return send_operation(env, left, c"**", right, native_exception);
    };
    let exponent = match exponent {
        Some(value) => Some(value),
        None => numeric_float(right, native_exception)?,
    };
    let Some(exponent) = exponent else {
        let mut detail = 0;
        let status = unsafe { nat_rust_float_cannot_coerce(env, right, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    };

    if base < 0.0 && (exponent.is_nan() || (exponent.is_finite() && exponent % 1.0 != 0.0)) {
        let (real, imaginary) = complex_power(base, exponent);
        let real = box_float(real, native_exception)?;
        let imaginary = box_float(imaginary, native_exception)?;
        let mut detail = 0;
        let status = unsafe { nat_rust_box_float_complex(real, imaginary, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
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
    let other = if float_operand(argument).is_some() {
        argument
    } else if let Some(number) = numeric_float(argument, native_exception)? {
        box_float(number, native_exception)?
    } else {
        let mut detail = 0;
        let status = unsafe { nat_rust_float_coerce_conversion(env, argument, native_exception, &mut detail) };
        read_value_outcome(status, detail)?
    };
    float_pair(other, receiver, native_exception)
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

// Keep the ABI tags in sync with float_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum FloatRounding {
    Floor,
    Ceil,
    Truncate,
    HalfUp,
    HalfDown,
    HalfEven,
}

extern "C" {
    fn floor(number: f64) -> f64;
    fn ceil(number: f64) -> f64;
    fn frexp(number: f64, exponent: *mut c_int) -> f64;
    fn nat_rust_round_float_decimal(
        env: *mut c_void, numerator: Value, denominator: Value, precision: c_int, mode: FloatRounding,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

impl FloatRounding {
    fn nearest(self) -> bool {
        matches!(self, Self::HalfUp | Self::HalfDown | Self::HalfEven)
    }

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
        let mut detail = 0;
        let status = unsafe {
            nat_rust_round_float_decimal(env, numerator, denominator, precision, self, native_exception, &mut detail)
        };
        read_value_outcome(status, detail)
    }
}

fn float_rounding(
    env: *mut c_void, receiver: Value, precision: c_int, mode: FloatRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some(number) = float_operand(receiver) else { unsafe { abort() } };
    if number == 0.0 {
        return Ok(if precision > 0 { receiver } else { Value::from_fixnum(0) });
    }
    let mode = match mode {
        FloatRounding::Truncate if number.is_sign_negative() => FloatRounding::Ceil,
        FloatRounding::Truncate => FloatRounding::Floor,
        mode => mode,
    };
    if !number.is_finite() {
        if precision == 0 && matches!(mode, FloatRounding::HalfEven) {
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
        if precision < -309 && (mode.nearest() || matches!(mode, FloatRounding::Floor) == (number > 0.0)) {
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
        && (mode.nearest() || matches!(mode, FloatRounding::Floor) == (number > 0.0))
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
    env: *mut c_void, receiver: Value, precision: c_int, mode: FloatRounding,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(float_rounding(env, receiver, precision, mode, native_exception), payload) }
}
