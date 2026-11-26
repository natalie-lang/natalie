use crate::{
    array_object::array_pair, box_complex, box_rational, complex_object::complex_parts,
    float_object::{box_float, float_operand, float_power_numbers, FloatOperation},
    integer_methods::{
        compare_integers, decimal_power, greatest_common_divisor, has_terminating_decimal, integer_error, integer_ratio_to_float, integral_power, is_integer,
        magnitude_bits, round_scaled_fraction, truncated_division, with_integer_text, DecimalRounding, IntegerArithmetic,
    },
    string_object::{allocate_sized_string, joined_string_size, nat_rust_ascii_encoding},
    nat_rust_visit_value, read_value_outcome, send_operation, try_coerce_operands, write_value_outcome, zero_division, NumericComparison, RubyResult, Status, Value,
};
use core::cmp::Ordering;
use core::ffi::{c_void, CStr};

// A Rational is an object header followed by these two Integers. Rust lays
// the object out itself; there's no C++ class.
#[repr(C)]
#[derive(Clone, Copy)]
struct RationalData {
    numerator: Value,
    denominator: Value,
}

// The payload follows the object header (Cell fields and ObjectData).
const RATIONAL_DATA_OFFSET: usize = 48;
const RATIONAL_SIZE: usize = RATIONAL_DATA_OFFSET + core::mem::size_of::<RationalData>();

fn rational_data(object: *const c_void) -> *mut RationalData {
    object.cast::<u8>().wrapping_add(RATIONAL_DATA_OFFSET).cast_mut().cast()
}

/// A new frozen Rational. The caller supplies a reduced fraction with a
/// positive denominator.
pub(crate) fn new_rational(numerator: Value, denominator: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Rational) };
    let cell = crate::object::allocate_object(klass, crate::object::RATIONAL, RATIONAL_SIZE, native_exception)?;
    unsafe {
        rational_data(cell.cast()).write(RationalData { numerator, denominator });
        crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
    }
    Ok(Value::from_bits(cell as u64))
}

/// A copy of a Rational, for dup and clone.
///
/// # Safety
/// `source` must be a live Rational and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_rational_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let fraction = unsafe { *rational_data(source.to_bits() as *const c_void) };
    unsafe { write_value_outcome(new_rational(fraction.numerator, fraction.denominator, native_exception), payload) }
}

/// Traces a Rational's payload; cell_dispatch.cpp traces the header.
///
/// # Safety
/// The object and visitor must be live, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_trace_rational_object(
    object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let fraction = unsafe { &*rational_data(object) };
    let status = unsafe { nat_rust_visit_value(visitor, fraction.numerator, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, fraction.denominator, native_exception, payload) }
}

/// The Rational for a rational literal such as `3/4r`.
///
/// # Safety
/// `env` must be live.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rational(env: *mut c_void, numerator: Value, denominator: Value) -> Value {
    match reduce_rational(env, numerator, denominator, core::ptr::null_mut()) {
        Ok(value) => value,
        Err(_) => unsafe { abort() },
    }
}

fn reduce_rational(
    env: *mut c_void, mut numerator: Value, mut denominator: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    if denominator.as_fixnum() == Some(0) {
        return zero_division(env, native_exception);
    }
    if compare_integers(denominator, zero) == Ordering::Less {
        numerator = IntegerArithmetic::Subtract.integral(zero, numerator, native_exception)?;
        denominator = IntegerArithmetic::Subtract.integral(zero, denominator, native_exception)?;
    }

    if denominator.as_fixnum() != Some(1) {
        let gcd = greatest_common_divisor(numerator, denominator, native_exception)?;
        if gcd.as_fixnum() != Some(1) {
            (numerator, _, _) = truncated_division(numerator, gcd, true, false, native_exception)?;
            (denominator, _, _) = truncated_division(denominator, gcd, true, false, native_exception)?;
        }
    }
    box_rational(numerator, denominator, native_exception)
}

pub(crate) fn scale_rational(
    env: *mut c_void, mut numerator: Value, mut denominator: Value, scale: i64, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if denominator.as_fixnum() == Some(0) {
        return zero_division(env, native_exception);
    }
    if numerator.as_fixnum() == Some(0) {
        return box_rational(numerator, Value::from_fixnum(1), native_exception);
    }
    if scale != 0 {
        let power = decimal_power(env, scale.unsigned_abs(), native_exception)?;
        if scale > 0 {
            numerator = IntegerArithmetic::Multiply.integral(numerator, power, native_exception)?;
        } else {
            denominator = IntegerArithmetic::Multiply.integral(denominator, power, native_exception)?;
        }
    }
    reduce_rational(env, numerator, denominator, native_exception)
}

fn rational_rounding(
    env: *mut c_void, receiver: Value, precision: Value, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((numerator, denominator)) = rational_parts(receiver) else { unsafe { abort() } };
    if !is_integer(precision) {
        return integer_error(env, c"TypeError", c"not an integer", native_exception);
    }
    let Some(precision) = precision.as_fixnum() else {
        return integer_error(env, c"ArgumentError", c"exponent is too large", native_exception);
    };
    if precision == 0 {
        return mode.round_quotient(numerator, denominator, native_exception);
    }

    let digits = precision.unsigned_abs();
    if precision > 0 {
        if digits >= u64::from(magnitude_bits(denominator)) && has_terminating_decimal(env, denominator, native_exception)? {
            return Ok(receiver);
        }
    } else {
        let zero = Value::from_fixnum(0);
        let negative = compare_integers(numerator, zero) == Ordering::Less;
        // Below half the rounding unit, only a directed result away from zero needs the scale.
        if numerator.as_fixnum() == Some(0) || ((mode.nearest() || mode.rounds_toward_zero(negative))
            && u64::from(magnitude_bits(numerator)) < digits.saturating_mul(3)) {
            return Ok(zero);
        }
    }

    let scale = decimal_power(env, digits, native_exception)?;
    let result = round_scaled_fraction(numerator, denominator, scale, precision < 0, mode, native_exception)?;
    if precision < 0 {
        return Ok(result);
    }
    reduce_rational(env, result, scale, native_exception)
}

/// # Safety
/// The components must be live Integers. The environment and outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_reduce_rational(
    env: *mut c_void, numerator: Value, denominator: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(reduce_rational(env, numerator, denominator, native_exception), payload) }
}

/// # Safety
/// The receiver must be a live Rational with a positive denominator.
/// The precision, environment, mode, and both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_rational_rounding(
    env: *mut c_void, receiver: Value, precision: Value, mode: DecimalRounding, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(rational_rounding(env, receiver, precision, mode, native_exception), payload) }
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum RationalOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
}

impl RationalOperation {
    fn method(self) -> &'static CStr {
        match self {
            Self::Add => c"+",
            Self::Subtract => c"-",
            Self::Multiply => c"*",
            Self::Divide => c"/",
            Self::Power => c"**",
        }
    }

    fn floats(self, left: f64, right: f64, native_exception: *mut c_void) -> RubyResult<Value> {
        let operation = match self {
            Self::Add => FloatOperation::Add,
            Self::Subtract => FloatOperation::Subtract,
            Self::Multiply => FloatOperation::Multiply,
            Self::Divide => FloatOperation::Divide,
            Self::Power => return float_power_numbers(left, right, native_exception),
        };
        box_float(operation.calculate(left, right), native_exception)
    }
}

extern "C" {
    fn abort() -> !;
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
}

pub(crate) fn rational_parts(value: Value) -> Option<(Value, Value)> {
    if unsafe { crate::object::nat_rust_value_type(value) } != crate::object::RATIONAL {
        return None;
    }
    let data = unsafe { &*rational_data(value.to_bits() as *const c_void) };
    Some((data.numerator, data.denominator))
}

pub(crate) fn integer_or_rational_parts(value: Value) -> Option<(Value, Value)> {
    if is_integer(value) {
        Some((value, Value::from_fixnum(1)))
    } else {
        rational_parts(value)
    }
}

fn rational_coercion_error(
    env: *mut c_void, other: Value, inspect_literals: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { rational_coercion_error_status(env, other, inspect_literals, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn rational_power(
    env: *mut c_void, receiver: Value, base: (Value, Value), exponent: (Value, Value), native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (numerator, denominator) = base;
    let (exponent, divisor) = exponent;
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if exponent.as_fixnum() == Some(0) {
        return box_rational(one, one, native_exception);
    }
    let negative = compare_integers(exponent, zero) == Ordering::Less;
    if numerator.as_fixnum() == Some(0) {
        return if negative { zero_division(env, native_exception) } else { Ok(receiver) };
    }
    if numerator.as_fixnum() == Some(1) && denominator.as_fixnum() == Some(1) {
        return Ok(receiver);
    }
    if divisor.as_fixnum() != Some(1) {
        let base = integer_ratio_to_float(env, numerator, denominator, 0, native_exception)?;
        let exponent = integer_ratio_to_float(env, exponent, divisor, 0, native_exception)?;
        return float_power_numbers(base, exponent, native_exception);
    }

    let (numerator, denominator, exponent) = if negative {
        let positive = IntegerArithmetic::Subtract.integral(zero, exponent, native_exception)?;
        (denominator, numerator, positive)
    } else {
        (numerator, denominator, exponent)
    };
    let numerator = integral_power(env, numerator, exponent, native_exception)?;
    let denominator = integral_power(env, denominator, exponent, native_exception)?;
    reduce_rational(env, numerator, denominator, native_exception)
}

pub(crate) fn divide_rational_parts(
    env: *mut c_void, left: (Value, Value), right: (Value, Value), native_exception: *mut c_void,
) -> RubyResult<Value> {
    if right.0.as_fixnum() == Some(0) {
        return zero_division(env, native_exception);
    }
    let numerator = IntegerArithmetic::Multiply.integral(left.0, right.1, native_exception)?;
    let denominator = IntegerArithmetic::Multiply.integral(left.1, right.0, native_exception)?;
    reduce_rational(env, numerator, denominator, native_exception)
}

fn rational_arithmetic(
    env: *mut c_void, mut receiver: Value, mut other: Value, operation: RationalOperation, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((numerator, denominator)) = rational_parts(receiver) else { unsafe { abort() } };
    if let Some(other) = float_operand(other) {
        let number = integer_ratio_to_float(env, numerator, denominator, 0, native_exception)?;
        return operation.floats(number, other, native_exception);
    }

    let Some((other_numerator, other_denominator)) = integer_or_rational_parts(other) else {
        if try_coerce_operands(env, &mut receiver, &mut other, false, native_exception)? {
            return send_operation(env, receiver, operation.method(), other, native_exception);
        }
        return rational_coercion_error(env, other, true, native_exception);
    };

    let multiply = |left, right| IntegerArithmetic::Multiply.integral(left, right, native_exception);
    let (result_numerator, result_denominator) = match operation {
        RationalOperation::Add | RationalOperation::Subtract => {
            let combine = if matches!(operation, RationalOperation::Add) {
                IntegerArithmetic::Add
            } else {
                IntegerArithmetic::Subtract
            };
            let right = multiply(other_numerator, denominator)?;
            if other_denominator.as_fixnum() == Some(1) {
                let numerator = combine.integral(numerator, right, native_exception)?;
                // Adding or subtracting an integer preserves the reduced denominator.
                return box_rational(numerator, denominator, native_exception);
            }
            let left = multiply(numerator, other_denominator)?;
            (combine.integral(left, right, native_exception)?, multiply(denominator, other_denominator)?)
        }
        RationalOperation::Multiply =>
            (multiply(numerator, other_numerator)?, multiply(denominator, other_denominator)?),
        RationalOperation::Divide => {
            return divide_rational_parts(env, (numerator, denominator), (other_numerator, other_denominator), native_exception);
        }
        RationalOperation::Power => {
            return rational_power(env, receiver, (numerator, denominator), (other_numerator, other_denominator), native_exception);
        }
    };
    reduce_rational(env, result_numerator, result_denominator, native_exception)
}

/// # Safety
/// The receiver must be a live Rational, the environment and both values must remain live
/// through dispatch, and the operation and both writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_rational_arithmetic(
    env: *mut c_void, receiver: Value, other: Value, operation: RationalOperation,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(rational_arithmetic(env, receiver, other, operation, native_exception), payload) }
}

fn compare_rational(
    env: *mut c_void, mut receiver: Value, mut other: Value, comparison: NumericComparison, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((numerator, denominator)) = rational_parts(receiver) else { unsafe { abort() } };
    if let Some(other) = float_operand(other) {
        let number = integer_ratio_to_float(env, numerator, denominator, 0, native_exception)?;
        return Ok(comparison.result(number.partial_cmp(&other)));
    }
    if let Some((other_numerator, other_denominator)) = integer_or_rational_parts(other) {
        let equal_denominators = compare_integers(denominator, other_denominator) == Ordering::Equal;
        if equal_denominators {
            return Ok(comparison.result(Some(compare_integers(numerator, other_numerator))));
        }
        if matches!(comparison, NumericComparison::Equal) {
            // Fractions stored in Rational objects are reduced.
            return Ok(Value::from_bool(false));
        }
        let multiply = |left, right| IntegerArithmetic::Multiply.integral(left, right, native_exception);
        let left = multiply(numerator, other_denominator)?;
        let right = multiply(other_numerator, denominator)?;
        return Ok(comparison.result(Some(compare_integers(left, right))));
    }
    if matches!(comparison, NumericComparison::Equal) {
        let equal = send_operation(env, other, comparison.method(), receiver, native_exception)?;
        return Ok(Value::from_bool(equal.is_truthy()));
    }
    if try_coerce_operands(env, &mut receiver, &mut other, true, native_exception)? {
        return send_operation(env, receiver, comparison.method(), other, native_exception);
    }
    Ok(Value::NIL)
}

fn coerce_rational(
    env: *mut c_void, receiver: Value, other: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if is_integer(other) {
        let fraction = box_rational(other, one, native_exception)?;
        return array_pair(fraction, receiver, native_exception);
    }
    if float_operand(other).is_some() {
        let Some((numerator, denominator)) = rational_parts(receiver) else { unsafe { abort() } };
        let number = integer_ratio_to_float(env, numerator, denominator, 0, native_exception)?;
        let number = box_float(number, native_exception)?;
        return array_pair(other, number, native_exception);
    }
    if rational_parts(other).is_some() {
        return array_pair(other, receiver, native_exception);
    }
    if let Some((real, imaginary)) = complex_parts(other) {
        // An inexact zero keeps the operation in the Complex domain.
        if float_operand(imaginary).is_none() && send_operation(env, imaginary, c"==", zero, native_exception)?.is_truthy() {
            let rational = if is_integer(real) {
                box_rational(real, one, native_exception)?
            } else if rational_parts(real).is_some() {
                real
            } else {
                crate::kernel_module::kernel_rational(env, real, None, true, native_exception)?
            };
            return array_pair(rational, receiver, native_exception);
        }
        let complex = box_complex(receiver, zero, native_exception)?;
        return array_pair(other, complex, native_exception);
    }
    rational_coercion_error(env, other, false, native_exception)
}

/// # Safety
/// The receiver must be a live Rational, the comparison must be Equal or Order,
/// and the environment, operand, and both writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_rational(
    env: *mut c_void, receiver: Value, other: Value, comparison: NumericComparison,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(compare_rational(env, receiver, other, comparison, native_exception), payload) }
}

/// # Safety
/// The receiver must be a live Rational. The environment, operand, and both
/// writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_coerce_rational(
    env: *mut c_void, receiver: Value, other: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(coerce_rational(env, receiver, other, native_exception), payload) }
}

// Keep these tags in sync with rational_object.cpp.
#[repr(u8)]
#[allow(dead_code)]
enum RationalUnary {
    Numerator,
    Denominator,
    Identity,
    Zero,
    ToFloat,
    MarshalDump,
    Inspect,
    ToString,
}

fn format_rational(
    env: *mut c_void, numerator: Value, denominator: Value, parens: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    with_integer_text(env, numerator, 10, native_exception, |numerator_bytes, numerator_length| {
        with_integer_text(env, denominator, 10, native_exception, |denominator_bytes, denominator_length| {
            let digits = joined_string_size(env, numerator_length, denominator_length, native_exception)?;
            let size = joined_string_size(env, digits, if parens { 3 } else { 1 }, native_exception)?;
            let encoding = unsafe { nat_rust_ascii_encoding() };
            let (result, bytes) = allocate_sized_string(size, encoding, native_exception)?;

            unsafe {
                let numerator_start = if parens {
                    bytes.write(b'(');
                    bytes.add(1)
                } else {
                    bytes
                };
                memcpy(numerator_start.cast(), numerator_bytes.cast(), numerator_length);
                let separator = numerator_start.add(numerator_length);
                separator.write(b'/');
                memcpy(separator.add(1).cast(), denominator_bytes.cast(), denominator_length);
                if parens {
                    bytes.add(size.wrapping_sub(1)).write(b')');
                }
            }
            Ok(result)
        })
    })
}

fn rational_unary(
    env: *mut c_void, receiver: Value, operation: RationalUnary, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((numerator, denominator)) = rational_parts(receiver) else { unsafe { abort() } };
    match operation {
        RationalUnary::Numerator => Ok(numerator),
        RationalUnary::Denominator => Ok(denominator),
        RationalUnary::Identity => Ok(receiver),
        RationalUnary::Zero => Ok(Value::from_bool(numerator.as_fixnum() == Some(0))),
        RationalUnary::ToFloat => {
            let number = integer_ratio_to_float(env, numerator, denominator, 0, native_exception)?;
            box_float(number, native_exception)
        }
        RationalUnary::MarshalDump => array_pair(numerator, denominator, native_exception),
        RationalUnary::Inspect | RationalUnary::ToString => {
            format_rational(env, numerator, denominator, matches!(operation, RationalUnary::Inspect), native_exception)
        }
    }
}

/// # Safety
/// The receiver must be a live Rational. The operation, environment, and
/// both writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_rational_unary(
    env: *mut c_void, receiver: Value, operation: RationalUnary, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(rational_unary(env, receiver, operation, native_exception), payload) }
}

extern "C" {
    fn nat_rust_rounding_mode(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn rational_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn arithmetic(env: *mut c_void, receiver: Value, other: Value, operation: RationalOperation, ne: *mut c_void) -> RubyResult<Value> {
    rational_outcome(|payload| unsafe { nat_rust_rational_arithmetic(env, receiver, other, operation, ne, payload) })
}

fn unary(env: *mut c_void, receiver: Value, operation: RationalUnary, ne: *mut c_void) -> RubyResult<Value> {
    rational_outcome(|payload| unsafe { nat_rust_rational_unary(env, receiver, operation, ne, payload) })
}

fn rounding(env: *mut c_void, receiver: Value, args: &crate::rust_method::MethodArgs, mode: DecimalRounding, ne: *mut c_void) -> RubyResult<Value> {
    let precision = if args.len() > 0 { args.get(0) } else { Value::from_fixnum(0) };
    rational_rounding(env, receiver, precision, mode, ne)
}

crate::rust_method::rust_method!(nat_rust_rational_add, |env, rational, args, _, _, ne| arithmetic(env, rational, args.get(0), RationalOperation::Add, ne));
crate::rust_method::rust_method!(nat_rust_rational_sub, |env, rational, args, _, _, ne| arithmetic(env, rational, args.get(0), RationalOperation::Subtract, ne));
crate::rust_method::rust_method!(nat_rust_rational_mul, |env, rational, args, _, _, ne| arithmetic(env, rational, args.get(0), RationalOperation::Multiply, ne));
crate::rust_method::rust_method!(nat_rust_rational_div, |env, rational, args, _, _, ne| arithmetic(env, rational, args.get(0), RationalOperation::Divide, ne));
crate::rust_method::rust_method!(nat_rust_rational_pow, |env, rational, args, _, _, ne| arithmetic(env, rational, args.get(0), RationalOperation::Power, ne));
crate::rust_method::rust_method!(nat_rust_rational_cmp, |env, rational, args, _, _, ne| {
    rational_outcome(|payload| unsafe { nat_rust_compare_rational(env, rational, args.get(0), NumericComparison::Order, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_rational_eq, |env, rational, args, _, _, ne| {
    rational_outcome(|payload| unsafe { nat_rust_compare_rational(env, rational, args.get(0), NumericComparison::Equal, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_rational_coerce, |env, rational, args, _, _, ne| coerce_rational(env, rational, args.get(0), ne));
crate::rust_method::rust_method!(nat_rust_rational_floor, |env, rational, args, _, _, ne| rounding(env, rational, &args, DecimalRounding::Floor, ne));
crate::rust_method::rust_method!(nat_rust_rational_ceil, |env, rational, args, _, _, ne| rounding(env, rational, &args, DecimalRounding::Ceil, ne));
crate::rust_method::rust_method!(nat_rust_rational_truncate, |env, rational, args, _, _, ne| rounding(env, rational, &args, DecimalRounding::Truncate, ne));
crate::rust_method::rust_method!(nat_rust_rational_round, |env, rational, args, keywords, _, ne| {
    let half = keywords.get(0).unwrap_or(Value::NIL);
    let mut detail = 0;
    let status = unsafe { nat_rust_rounding_mode(env, half, ne, &mut detail) };
    let mode = crate::read_outcome(status, detail)?;
    let mode = match mode {
        4 => DecimalRounding::HalfDown,
        5 => DecimalRounding::HalfEven,
        _ => DecimalRounding::HalfUp,
    };
    rounding(env, rational, &args, mode, ne)
});
crate::rust_method::rust_method!(nat_rust_rational_to_i, |env, rational, _, _, _, ne| {
    rational_rounding(env, rational, Value::from_fixnum(0), DecimalRounding::Truncate, ne)
});
crate::rust_method::rust_method!(nat_rust_rational_numerator, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::Numerator, ne));
crate::rust_method::rust_method!(nat_rust_rational_denominator, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::Denominator, ne));
crate::rust_method::rust_method!(nat_rust_rational_to_r, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::Identity, ne));
crate::rust_method::rust_method!(nat_rust_rational_zero_p, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::Zero, ne));
crate::rust_method::rust_method!(nat_rust_rational_to_f, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::ToFloat, ne));
crate::rust_method::rust_method!(nat_rust_rational_marshal_dump, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::MarshalDump, ne));
crate::rust_method::rust_method!(nat_rust_rational_inspect, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::Inspect, ne));
crate::rust_method::rust_method!(nat_rust_rational_to_s, |env, rational, _, _, _, ne| unary(env, rational, RationalUnary::ToString, ne));

unsafe fn rational_coercion_error_status(env: *mut c_void, other: Value, inspect_literals: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let description = if inspect_literals { Part::DescribeSymbol(other) } else { Part::ClassOf(other) };
        raise(env, c"TypeError", &[description, Part::Text(b" can't be coerced into Rational")], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}
