use crate::{
    box_rational,
    integer_methods::{
        compare_integers, fixnum_if_in_range, greatest_common_divisor, has_terminating_decimal, integer_error, integral_power, is_integer,
        magnitude_bits, round_scaled_fraction, truncated_division, DecimalRounding, IntegerArithmetic,
    },
    write_value_outcome, zero_division, RubyResult, Status, Value,
};
use core::cmp::Ordering;
use core::ffi::c_void;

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

fn rational_rounding(
    env: *mut c_void, receiver: Value, numerator: Value, denominator: Value, precision: Value,
    mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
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

    let Some(digits) = fixnum_if_in_range(i128::from(digits)) else {
        return integer_error(env, c"ArgumentError", c"exponent is too large", native_exception);
    };
    let scale = integral_power(env, Value::from_fixnum(10), digits, native_exception)?;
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
/// The receiver must be a live Rational with the supplied components and a positive denominator.
/// The precision, environment, mode, and both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_rational_rounding(
    env: *mut c_void, receiver: Value, numerator: Value, denominator: Value, precision: Value,
    mode: DecimalRounding, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(rational_rounding(env, receiver, numerator, denominator, precision, mode, native_exception), payload) }
}
