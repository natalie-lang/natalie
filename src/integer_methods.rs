use crate::{
    arithmetic_sequence_object::finite_float_count, array_object::array_pair, box_rational, coerce_operands, send_operation,
    float_object::{box_float, compare_float_and_integer, float_divmod_numbers, float_domain_error, float_operand, float_power_numbers, float_to_integer, numeric_float},
    read_outcome, read_value_outcome, write_value_outcome, zero_division, Block, NumericComparison, RubyResult, Status, Value,
};
use core::cmp::Ordering;
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::null_mut;

#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerIteration {
    Times,
    Upto,
    Downto,
}

enum Endpoint {
    Integer(Value),
    Unbounded,
    Empty,
    Dynamic(Value),
}

extern "C" {
    fn floor(value: f64) -> f64;
    fn ceil(value: f64) -> f64;
    fn abort() -> !;
    fn nat_rust_value_is_integer(value: Value) -> bool;
    fn nat_rust_compare_integers(left: Value, right: Value) -> i32;
    fn nat_rust_offset_iteration_integer(value: Value, offset: i32, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_count_iteration_integers(low: Value, high: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_integer_iteration_rational_limit(
        endpoint: Value, descending: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_iteration_past_endpoint(
        env: *mut c_void, current: Value, endpoint: Value, descending: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_iteration_dynamic_size(
        env: *mut c_void, start: Value, endpoint: Value, descending: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_iteration_enumerator(
        env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

impl IntegerIteration {
    fn descending(self) -> bool {
        matches!(self, Self::Downto)
    }

    fn start(self, receiver: Value) -> Value {
        if matches!(self, Self::Times) { Value::from_fixnum(0) } else { receiver }
    }

    fn past_integer(self, order: Ordering) -> bool {
        match self {
            Self::Times => order != Ordering::Less,
            Self::Upto => order == Ordering::Greater,
            Self::Downto => order == Ordering::Less,
        }
    }

    fn endpoint(
        self, env: *mut c_void, receiver: Value, value: Value, sizing: bool, native_exception: *mut c_void,
    ) -> RubyResult<Endpoint> {
        if matches!(self, Self::Times) {
            return Ok(Endpoint::Integer(receiver));
        }
        if value.as_fixnum().is_some() || unsafe { nat_rust_value_is_integer(value) } {
            return Ok(Endpoint::Integer(value));
        }
        let Some(number) = float_operand(value) else {
            let mut detail = 0;
            let status = unsafe {
                nat_rust_integer_iteration_rational_limit(value, self.descending(), native_exception, &mut detail)
            };
            let integral = read_value_outcome(status, detail)?;
            return Ok(if integral.is_nil() { Endpoint::Dynamic(value) } else { Endpoint::Integer(integral) });
        };
        if number.is_nan() {
            if sizing {
                float_domain_error(env, number, native_exception)?;
            }
            return Ok(Endpoint::Unbounded);
        }
        if number.is_infinite() {
            return Ok(if number.is_sign_negative() == self.descending() { Endpoint::Unbounded } else { Endpoint::Empty });
        }
        let integral = if self.descending() { unsafe { ceil(number) } } else { unsafe { floor(number) } };
        Ok(Endpoint::Integer(float_to_integer(env, integral, native_exception)?))
    }
}

fn compare_integers(left: Value, right: Value) -> Ordering {
    if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
        return left.cmp(&right);
    }
    unsafe { nat_rust_compare_integers(left, right) }.cmp(&0)
}

fn step_integer(current: Value, offset: i32, native_exception: *mut c_void) -> RubyResult<Value> {
    if let Some(number) = current.as_fixnum() {
        let next = number.wrapping_add(i64::from(offset));
        if (-(1i64 << 62)..(1i64 << 62)).contains(&next) {
            return Ok(Value::from_fixnum(next));
        }
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_offset_iteration_integer(current, offset, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn past_dynamic(
    env: *mut c_void, current: Value, endpoint: Value, mode: IntegerIteration, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_integer_iteration_past_endpoint(env, current, endpoint, mode.descending(), native_exception, &mut detail)
    };
    Ok(read_outcome(status, detail)? != 0)
}

fn iterate_integer(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if block.is_null() {
        let mut detail = 0;
        let status = unsafe { nat_rust_integer_iteration_enumerator(env, receiver, limit, mode, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }

    let endpoint = mode.endpoint(env, receiver, limit, false, native_exception)?;
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let mut current = mode.start(receiver);
    let offset = if mode.descending() { -1 } else { 1 };
    loop {
        match endpoint {
            Endpoint::Integer(value) => {
                let order = compare_integers(current, value);
                if mode.past_integer(order) {
                    break;
                }
                block.run(&[current])?;
                if order == Ordering::Equal {
                    break;
                }
            },
            Endpoint::Empty => break,
            Endpoint::Unbounded => { block.run(&[current])?; },
            Endpoint::Dynamic(value) => {
                if past_dynamic(env, current, value, mode, native_exception)? {
                    break;
                }
                block.run(&[current])?;
            },
        }
        current = step_integer(current, offset, native_exception)?;
    }
    Ok(receiver)
}

fn iteration_size(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let start = mode.start(receiver);
    if !matches!(mode, IntegerIteration::Times) {
        if let Some(endpoint) = float_operand(limit).filter(|value| value.is_finite()) {
            let Some(start) = numeric_float(start, native_exception)? else { unsafe { abort() } };
            let step = if mode.descending() { -1.0 } else { 1.0 };
            let size = finite_float_count(start, endpoint, step, false);
            return if size.is_infinite() {
                box_float(size, native_exception)
            } else {
                float_to_integer(env, size, native_exception)
            };
        }
    }
    match mode.endpoint(env, receiver, limit, true, native_exception)? {
        Endpoint::Integer(endpoint) if mode.past_integer(compare_integers(start, endpoint)) => Ok(Value::from_fixnum(0)),
        Endpoint::Integer(_) if matches!(mode, IntegerIteration::Times) => Ok(receiver),
        Endpoint::Integer(endpoint) => {
            let (low, high) = if mode.descending() { (endpoint, start) } else { (start, endpoint) };
            if let (Some(low), Some(high)) = (low.as_fixnum(), high.as_fixnum()) {
                let size = i128::from(high).wrapping_sub(i128::from(low)).wrapping_add(1);
                if size < (1i128 << 62) {
                    return Ok(Value::from_fixnum(size as i64));
                }
            }
            let mut detail = 0;
            let status = unsafe { nat_rust_count_iteration_integers(low, high, native_exception, &mut detail) };
            read_value_outcome(status, detail)
        },
        Endpoint::Unbounded => box_float(f64::INFINITY, native_exception),
        Endpoint::Empty => Ok(Value::from_fixnum(0)),
        Endpoint::Dynamic(endpoint) => {
            if past_dynamic(env, start, endpoint, mode, native_exception)? {
                return Ok(Value::from_fixnum(0));
            }
            let mut detail = 0;
            let status = unsafe {
                nat_rust_integer_iteration_dynamic_size(env, start, endpoint, mode.descending(), native_exception, &mut detail)
            };
            read_value_outcome(status, detail)
        },
    }
}

/// # Safety
///
/// The caller supplies a live Integer, environment, endpoint and optional
/// block, a valid iteration tag, and two writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_iterate_integer(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(iterate_integer(env, receiver, limit, mode, block, native_exception), payload) }
}

/// # Safety
///
/// The captured Integer and endpoint must be live. The iteration tag and
/// both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_iteration_size(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(iteration_size(env, receiver, limit, mode, native_exception), payload) }
}

// Use a table for variable powers of two. The object-only debug build
// cannot link the precondition checks emitted by Rust's variable shifts.
pub(crate) const BINARY_SCALES: [u64; 63] = {
    let mut scales = [1; 63];
    let mut index = 1;
    while index < scales.len() {
        scales[index] = scales[index - 1] << 1;
        index += 1;
    }
    scales
};


// Keep the ABI tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerBits {
    And,
    Or,
    Xor,
    Complement,
    Left,
    Right,
    Length,
    Size,
}


extern "C" {
    fn nat_rust_integer_bitwise_native(
        left: Value, right: Value, operation: IntegerBits, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_coercion_error(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_bitwise_delegate(
        env: *mut c_void, left: Value, right: Value, method: *const c_char, original: Value,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_shift_count(
        env: *mut c_void, count: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_shift_native(
        number: Value, shift: u64, left: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_shift_too_wide(
        env: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_magnitude_bits(number: Value, negative_power_of_two: *mut bool) -> u32;
}

fn is_integer(value: Value) -> bool {
    value.as_fixnum().is_some() || unsafe { nat_rust_value_is_integer(value) }
}

impl IntegerBits {
    fn method(self) -> &'static CStr {
        match self {
            Self::And => c"&",
            Self::Or => c"|",
            Self::Xor => c"^",
            _ => unsafe { abort() },
        }
    }

    fn binary(self, env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let mut detail = 0;
        if !is_integer(right) {
            let original = right;
            coerce_operands(env, &mut left, &mut right, native_exception)?;
            if !is_integer(left) {
                let status = unsafe {
                    nat_rust_integer_bitwise_delegate(env, left, right, self.method().as_ptr(), original, native_exception, &mut detail)
                };
                return read_value_outcome(status, detail);
            }
            if !is_integer(right) {
                return integer_coercion_error(env, right, native_exception);
            }
        }

        if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
            let value = match self {
                Self::And => left & right,
                Self::Or => left | right,
                Self::Xor => left ^ right,
                _ => unsafe { abort() },
            };
            return Ok(Value::from_fixnum(value));
        }
        let status = unsafe { nat_rust_integer_bitwise_native(left, right, self, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    }

    fn width(self, value: Value) -> Value {
        if let Some(number) = value.as_fixnum() {
            let width = if matches!(self, Self::Size) {
                core::mem::size_of::<i64>() as u32
            } else {
                let magnitude = if number < 0 { !number } else { number };
                64u32.wrapping_sub(magnitude.leading_zeros())
            };
            return Value::from_fixnum(i64::from(width));
        }
        let mut negative_power_of_two = false;
        let correction = if matches!(self, Self::Length) { &mut negative_power_of_two } else { core::ptr::null_mut() };
        let width = unsafe { nat_rust_integer_magnitude_bits(value, correction) };
        let width = if matches!(self, Self::Size) { u64::from(width).wrapping_add(7) / 8 } else { u64::from(width).wrapping_sub(u64::from(negative_power_of_two)) };
        Value::from_fixnum(width as i64)
    }
}

fn shifted_fixnum(number: i64, distance: u64, left: bool) -> Option<Value> {
    let factor = BINARY_SCALES.get(distance as usize).copied();
    if left {
        let wide = i128::from(number).wrapping_mul(i128::from(factor?));
        return fixnum_if_in_range(wide);
    }
    let extension = if number < 0 { -1 } else { 0 };
    let Some(factor) = factor else { return Some(Value::from_fixnum(extension)) };
    // Divide the unsigned bits that differ from the infinite sign bits.
    let magnitude = ((number ^ extension) as u64).checked_div(factor)?;
    Some(Value::from_fixnum((magnitude as i64) ^ extension))
}

fn integer_shift(
    env: *mut c_void, value: Value, arg: Value, left: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let count = if is_integer(arg) {
        arg
    } else {
        let status = unsafe { nat_rust_integer_shift_count(env, arg, native_exception, &mut detail) };
        read_value_outcome(status, detail)?
    };
    if value.as_fixnum() == Some(0) || count.as_fixnum() == Some(0) {
        return Ok(value);
    }

    let zero = Value::from_fixnum(0);
    let left = left != (compare_integers(count, zero) == Ordering::Less);
    if let Some(distance) = count.as_fixnum().map(i64::unsigned_abs) {
        if let Some(result) = value.as_fixnum().and_then(|number| shifted_fixnum(number, distance, left)) {
            return Ok(result);
        }
        if !left || distance < (1u64 << 32) {
            let status = unsafe { nat_rust_integer_shift_native(value, distance, left, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        }
    } else if !left {
        return Ok(Value::from_fixnum(if compare_integers(value, zero) == Ordering::Less { -1 } else { 0 }));
    }

    let status = unsafe { nat_rust_integer_shift_too_wide(env, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn integer_bits(
    env: *mut c_void, value: Value, operand: Value, operation: IntegerBits, native_exception: *mut c_void,
) -> RubyResult<Value> {
    match operation {
        IntegerBits::And | IntegerBits::Or | IntegerBits::Xor => operation.binary(env, value, operand, native_exception),
        IntegerBits::Length | IntegerBits::Size => Ok(operation.width(value)),
        IntegerBits::Left | IntegerBits::Right => integer_shift(env, value, operand, matches!(operation, IntegerBits::Left), native_exception),
        IntegerBits::Complement => {
            if let Some(number) = value.as_fixnum() {
                return Ok(Value::from_fixnum(!number));
            }
            let mut detail = 0;
            let status = unsafe { nat_rust_integer_bitwise_native(value, Value::NIL, operation, native_exception, &mut detail) };
            read_value_outcome(status, detail)
        },
    }
}

/// # Safety
///
/// The receiver is a live Integer, and the environment and operand must
/// remain live through dispatch. The tag and both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_bits(
    env: *mut c_void, value: Value, operand: Value, operation: IntegerBits, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_bits(env, value, operand, operation, native_exception), payload) }
}

fn fixnum_if_in_range(value: i128) -> Option<Value> {
    (-(1i128 << 62)..(1i128 << 62)).contains(&value).then(|| Value::from_fixnum(value as i64))
}

fn integer_coercion_error(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_integer_coercion_error(env, value, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

// Keep the ABI tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerArithmetic {
    Add,
    Subtract,
    Multiply,
    Negate,
    Absolute,
    Successor,
    Predecessor,
    Divide,
    Modulo,
    Divmod,
}

extern "C" {
    fn nat_rust_integer_arithmetic_native(
        left: Value, right: Value, operation: IntegerArithmetic, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_truncated_divmod(
        left: Value, right: Value, quotient: *mut Value, remainder: *mut Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn truncated_division(
    left: Value, right: Value, want_quotient: bool, want_remainder: bool, native_exception: *mut c_void,
) -> RubyResult<(Value, Value, bool)> {
    if let (Some(dividend), Some(divisor)) = (left.as_fixnum(), right.as_fixnum()) {
        let Some(remainder) = dividend.checked_rem(divisor) else { unsafe { abort() } };
        let quotient = if want_quotient {
            dividend.checked_div(divisor).and_then(|number| fixnum_if_in_range(i128::from(number)))
        } else {
            Some(Value::NIL)
        };
        if let Some(quotient) = quotient {
            return Ok((quotient, Value::from_fixnum(remainder), remainder != 0));
        }
    }

    let mut quotient = Value::NIL;
    let mut remainder = Value::NIL;
    let mut detail = 0;
    let status = unsafe {
        nat_rust_integer_truncated_divmod(
            left, right,
            if want_quotient { &mut quotient } else { null_mut() },
            if want_remainder { &mut remainder } else { null_mut() },
            native_exception, &mut detail,
        )
    };
    Ok((quotient, remainder, read_outcome(status, detail)? != 0))
}

impl IntegerArithmetic {
    fn method(self) -> &'static CStr {
        match self {
            Self::Add => c"+",
            Self::Subtract => c"-",
            Self::Multiply => c"*",
            Self::Divide => c"/",
            Self::Modulo => c"%",
            Self::Divmod => c"divmod",
            _ => unsafe { abort() },
        }
    }

    fn integral(self, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
            let left = i128::from(left);
            let right = i128::from(right);
            let result = match self {
                Self::Add => left.wrapping_add(right),
                Self::Subtract => left.wrapping_sub(right),
                Self::Multiply => left.wrapping_mul(right),
                _ => unsafe { abort() },
            };
            if let Some(result) = fixnum_if_in_range(result) {
                return Ok(result);
            }
        }
        if matches!(self, Self::Multiply) && (left.as_fixnum() == Some(0) || right.as_fixnum() == Some(0)) {
            return Ok(Value::from_fixnum(0));
        }

        let mut detail = 0;
        let status = unsafe { nat_rust_integer_arithmetic_native(left, right, self, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    }

    fn float_result(self, env: *mut c_void, left: Value, right: f64, native_exception: *mut c_void) -> RubyResult<Value> {
        let Some(left) = numeric_float(left, native_exception)? else { unsafe { abort() } };
        let result = match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => left / right,
            Self::Modulo | Self::Divmod => {
                return float_divmod_numbers(env, left, right, matches!(self, Self::Divmod), native_exception);
            }
            _ => unsafe { abort() },
        };
        box_float(result, native_exception)
    }

    fn division_result(self, quotient: Value, remainder: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        match self {
            Self::Divide => Ok(quotient),
            Self::Modulo => Ok(remainder),
            Self::Divmod => array_pair(quotient, remainder, native_exception),
            _ => unsafe { abort() },
        }
    }

    fn divide_integers(self, env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let zero = Value::from_fixnum(0);
        let divisor_order = compare_integers(right, zero);
        if divisor_order == Ordering::Equal {
            return zero_division(env, native_exception);
        }

        let want_quotient = !matches!(self, Self::Modulo);
        let want_remainder = !matches!(self, Self::Divide);
        let (mut quotient, mut remainder, remainder_nonzero) =
            truncated_division(left, right, want_quotient, want_remainder, native_exception)?;
        if remainder_nonzero && (compare_integers(left, zero) == Ordering::Less) != (divisor_order == Ordering::Less) {
            if want_quotient {
                quotient = Self::Subtract.integral(quotient, Value::from_fixnum(1), native_exception)?;
            }
            if want_remainder {
                remainder = Self::Add.integral(remainder, right, native_exception)?;
            }
        }
        self.division_result(quotient, remainder, native_exception)
    }

    fn integer_result(
        self, env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        match self {
            Self::Divide | Self::Modulo | Self::Divmod => self.divide_integers(env, left, right, native_exception),
            _ => self.integral(left, right, native_exception),
        }
    }

    fn binary(self, env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if is_integer(right) {
            return self.integer_result(env, left, right, native_exception);
        }
        if let Some(right) = float_operand(right) {
            return self.float_result(env, left, right, native_exception);
        }
        coerce_operands(env, &mut left, &mut right, native_exception)?;
        if !is_integer(left) {
            return send_operation(env, left, self.method(), right, native_exception);
        }
        if is_integer(right) {
            return self.integer_result(env, left, right, native_exception);
        }
        if let Some(right) = float_operand(right) {
            return self.float_result(env, left, right, native_exception);
        }
        integer_coercion_error(env, right, native_exception)
    }
}

fn integer_arithmetic(
    env: *mut c_void, left: Value, right: Value, operation: IntegerArithmetic, native_exception: *mut c_void,
) -> RubyResult<Value> {
    use IntegerArithmetic::*;
    let zero = Value::from_fixnum(0);
    match operation {
        Add | Subtract | Multiply | Divide | Modulo | Divmod => operation.binary(env, left, right, native_exception),
        Successor => step_integer(left, 1, native_exception),
        Predecessor => step_integer(left, -1, native_exception),
        Absolute if compare_integers(left, zero) != Ordering::Less => Ok(left),
        Absolute | Negate => Subtract.integral(zero, left, native_exception),
    }
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and operand must
/// remain live through dispatch, with a valid tag and writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_arithmetic(
    env: *mut c_void, left: Value, right: Value, operation: IntegerArithmetic, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_arithmetic(env, left, right, operation, native_exception), payload) }
}

extern "C" {
    fn nat_rust_try_coerce_integer_operands(
        env: *mut c_void, left: *mut Value, right: *mut Value, allow_nil: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_comparison_error(
        env: *mut c_void, right: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn try_coerce_integer_operands(
    env: *mut c_void, left: &mut Value, right: &mut Value, allow_nil: bool, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut detail = 0;
    let status = unsafe { nat_rust_try_coerce_integer_operands(env, left, right, allow_nil, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? != 0)
}

fn compare_integer(
    env: *mut c_void, mut left: Value, mut right: Value, comparison: NumericComparison, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if is_integer(right) {
        return Ok(comparison.result(Some(compare_integers(left, right))));
    }
    if let Some(number) = float_operand(right) {
        let order = compare_float_and_integer(number, left, native_exception)?.map(Ordering::reverse);
        return Ok(comparison.result(order));
    }
    if matches!(comparison, NumericComparison::Equal) {
        let equal = send_operation(env, right, comparison.method(), left, native_exception)?;
        return Ok(Value::from_bool(equal.is_truthy()));
    }

    if try_coerce_integer_operands(env, &mut left, &mut right, true, native_exception)? {
        return send_operation(env, left, comparison.method(), right, native_exception);
    }
    if matches!(comparison, NumericComparison::Order) {
        return Ok(Value::NIL);
    }

    let mut detail = 0;
    let status = unsafe { nat_rust_integer_comparison_error(env, right, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and operand must
/// remain live through dispatch, with a valid tag and writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_integer(
    env: *mut c_void, left: Value, right: Value, comparison: NumericComparison, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(compare_integer(env, left, right, comparison, native_exception), payload) }
}

extern "C" {
    fn nat_rust_bignum_magnitude_bit(exponent: Value, index: u32) -> bool;
    fn nat_rust_bignum_decimal_width(base: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_complex_power_base(
        env: *mut c_void, base: Value, exponent: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_integer_power_error(
        env: *mut c_void, error: *const c_char, message: *const c_char, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn power_error(
    env: *mut c_void, error: &CStr, message: &CStr, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_integer_power_error(env, error.as_ptr(), message.as_ptr(), native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn magnitude_bits(value: Value) -> u32 {
    if let Some(number) = value.as_fixnum() {
        return 64u32.wrapping_sub(number.unsigned_abs().leading_zeros());
    }
    unsafe { nat_rust_integer_magnitude_bits(value, null_mut()) }
}

fn exponent_bit(exponent: Value, index: u32) -> bool {
    if let Some(number) = exponent.as_fixnum() {
        return BINARY_SCALES.get(index as usize).is_some_and(|mask| number as u64 & mask != 0);
    }
    unsafe { nat_rust_bignum_magnitude_bit(exponent, index) }
}

fn power_decimal_width(base: Value, native_exception: *mut c_void) -> RubyResult<u64> {
    if let Some(number) = base.as_fixnum() {
        let mut width: u64 = if number < 0 { 2 } else { 1 };
        let mut magnitude = number.unsigned_abs();
        while magnitude >= 10 {
            magnitude /= 10;
            width = width.wrapping_add(1);
        }
        return Ok(width);
    }

    let mut detail = 0;
    let status = unsafe { nat_rust_bignum_decimal_width(base, native_exception, &mut detail) };
    read_outcome(status, detail)
}

fn integral_power(env: *mut c_void, mut base: Value, exponent: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if exponent.as_fixnum() == Some(0) {
        return Ok(one);
    }
    if exponent.as_fixnum() == Some(1) {
        return Ok(base);
    }

    let reciprocal = compare_integers(exponent, zero) == Ordering::Less;
    match base.as_fixnum() {
        Some(0) if reciprocal => return zero_division(env, native_exception),
        Some(0 | 1) => return Ok(base),
        Some(-1) => return Ok(if exponent_bit(exponent, 0) { base } else { one }),
        _ => {}
    }

    // Keep Natalie's decimal-width limit for exact powers and apply it to
    // the denominator of a reciprocal as well.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let magnitude = exponent.as_fixnum().map(i64::unsigned_abs);
    let magnitude = match magnitude {
        Some(magnitude) if magnitude <= LIMIT => magnitude,
        _ => return power_error(env, c"ArgumentError", c"exponent is too large", native_exception),
    };
    let width = power_decimal_width(base, native_exception)?;
    if !matches!(width.checked_mul(magnitude), Some(size) if size <= LIMIT) {
        return power_error(env, c"ArgumentError", c"exponent is too large", native_exception);
    }

    let mut numerator = one;
    if reciprocal && compare_integers(base, zero) == Ordering::Less {
        base = IntegerArithmetic::Subtract.integral(zero, base, native_exception)?;
        if magnitude & 1 != 0 {
            numerator = Value::NEGATIVE_ONE;
        }
    }

    let mut remaining = magnitude;
    let mut result = one;
    while remaining != 0 {
        if remaining & 1 != 0 {
            result = IntegerArithmetic::Multiply.integral(result, base, native_exception)?;
        }
        remaining >>= 1;
        if remaining != 0 {
            base = IntegerArithmetic::Multiply.integral(base, base, native_exception)?;
        }
    }
    if reciprocal { box_rational(numerator, result, native_exception) } else { Ok(result) }
}

fn modular_power(
    env: *mut c_void, base: Value, exponent: Value, modulus: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if !is_integer(exponent) {
        return power_error(env, c"TypeError", c"Integer#pow() 2nd argument not allowed unless a 1st argument is integer", native_exception);
    }
    if compare_integers(exponent, zero) == Ordering::Less {
        return power_error(env, c"RangeError", c"Integer#pow() 1st argument cannot be negative when 2nd argument specified", native_exception);
    }
    if !is_integer(modulus) {
        return power_error(env, c"TypeError", c"Integer#pow() 2nd argument not allowed unless all arguments are integers", native_exception);
    }

    // Ruby returns immediately for a zero base and a positive exponent.
    if base.as_fixnum() == Some(0) && exponent.as_fixnum() != Some(0) {
        return Ok(zero);
    }
    if modulus.as_fixnum() == Some(0) {
        return zero_division(env, native_exception);
    }
    if matches!(modulus.as_fixnum(), Some(-1 | 1)) {
        return Ok(zero);
    }

    let negative_modulus = compare_integers(modulus, zero) == Ordering::Less;
    let modulus = if negative_modulus {
        IntegerArithmetic::Subtract.integral(zero, modulus, native_exception)?
    } else {
        modulus
    };
    // Keep intermediate powers in [0, |modulus|) and give the final
    // remainder the divisor's sign.
    let reduce = |value| IntegerArithmetic::Modulo.divide_integers(env, value, modulus, native_exception);
    let mut result = one;
    let mut factor = if exponent.as_fixnum() == Some(0) { one } else { reduce(base)? };
    if factor.as_fixnum() == Some(0) {
        return Ok(factor);
    }
    let bit_count = magnitude_bits(exponent);
    let multiply_reduced = |left, right| {
        reduce(IntegerArithmetic::Multiply.integral(left, right, native_exception)?)
    };
    let mut index = 0u32;
    while index < bit_count {
        if exponent_bit(exponent, index) {
            result = multiply_reduced(result, factor)?;
        }
        index = index.wrapping_add(1);
        if index < bit_count {
            factor = multiply_reduced(factor, factor)?;
        }
    }
    if negative_modulus && result.as_fixnum() != Some(0) {
        IntegerArithmetic::Subtract.integral(result, modulus, native_exception)
    } else {
        Ok(result)
    }
}

fn integer_power(
    env: *mut c_void, mut base: Value, mut exponent: Value, modulus: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if let Some(modulus) = modulus {
        return modular_power(env, base, exponent, modulus, native_exception);
    }
    if is_integer(exponent) {
        return integral_power(env, base, exponent, native_exception);
    }
    if let Some(exponent) = float_operand(exponent) {
        let Some(base) = numeric_float(base, native_exception)? else { unsafe { abort() } };
        return float_power_numbers(base, exponent, native_exception);
    }
    if compare_integers(base, Value::from_fixnum(0)) == Ordering::Less {
        let mut detail = 0;
        let status = unsafe { nat_rust_complex_power_base(env, base, exponent, native_exception, &mut detail) };
        let complex = read_value_outcome(status, detail)?;
        if !complex.is_nil() {
            return send_operation(env, complex, c"**", exponent, native_exception);
        }
    }
    if try_coerce_integer_operands(env, &mut base, &mut exponent, false, native_exception)? {
        return send_operation(env, base, c"**", exponent, native_exception);
    }
    integer_coercion_error(env, exponent, native_exception)
}

/// # Safety
///
/// The base must be a live Integer, the environment and operands must remain
/// live through Ruby dispatch, and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_power(
    env: *mut c_void, base: Value, exponent: Value, modulus: Value, has_modulus: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let modulus = has_modulus.then_some(modulus);
    unsafe { write_value_outcome(integer_power(env, base, exponent, modulus, native_exception), payload) }
}

// Keep these tags in sync with rounding_mode.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum DecimalRounding {
    Floor,
    Ceil,
    Truncate,
    HalfUp,
    HalfDown,
    HalfEven,
}

impl DecimalRounding {
    pub(crate) fn nearest(self) -> bool {
        matches!(self, Self::HalfUp | Self::HalfDown | Self::HalfEven)
    }

    fn rounds_toward_zero(self, negative: bool) -> bool {
        match self {
            Self::Floor => !negative,
            Self::Ceil => negative,
            Self::Truncate => true,
            _ => false,
        }
    }

    fn round_quotient(self, numerator: Value, denominator: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let (quotient, remainder, nonzero) = truncated_division(numerator, denominator, true, true, native_exception)?;
        if !nonzero {
            return Ok(quotient);
        }

        let zero = Value::from_fixnum(0);
        let negative = compare_integers(numerator, zero) == Ordering::Less;
        if self.rounds_toward_zero(negative) {
            return Ok(quotient);
        }
        let step = if negative { -1 } else { 1 };
        if self.nearest() {
            let magnitude = if negative {
                IntegerArithmetic::Subtract.integral(zero, remainder, native_exception)?
            } else {
                remainder
            };
            let twice = IntegerArithmetic::Add.integral(magnitude, magnitude, native_exception)?;
            let ties_away = matches!(self, Self::HalfUp) || (matches!(self, Self::HalfEven) && exponent_bit(quotient, 0));
            match compare_integers(twice, denominator) {
                Ordering::Less => return Ok(quotient),
                Ordering::Equal if !ties_away => return Ok(quotient),
                _ => {}
            }
        }
        step_integer(quotient, step, native_exception)
    }
}

// For a negative precision the result is an Integer multiple of the scale.
// For a nonnegative precision it is the coefficient of a decimal fraction.
pub(crate) fn round_decimal_fraction(
    env: *mut c_void, numerator: Value, denominator: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let digits = Value::from_fixnum(i64::from(precision.unsigned_abs()));
    let scale = integral_power(env, Value::from_fixnum(10), digits, native_exception)?;
    let multiply = |left, right| IntegerArithmetic::Multiply.integral(left, right, native_exception);
    if precision < 0 {
        let divisor = if denominator.as_fixnum() == Some(1) { scale } else { multiply(denominator, scale)? };
        let quotient = mode.round_quotient(numerator, divisor, native_exception)?;
        return multiply(quotient, scale);
    }
    mode.round_quotient(multiply(numerator, scale)?, denominator, native_exception)
}

fn integer_rounding(
    env: *mut c_void, number: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if precision >= 0 || number.as_fixnum() == Some(0) {
        return Ok(number);
    }

    let zero = Value::from_fixnum(0);
    let negative = compare_integers(number, zero) == Ordering::Less;
    // 2^(3 * digits - 1) is smaller than half of 10^digits. If the
    // magnitude fits in fewer than 3 * digits bits, rounding can be zero
    // without constructing a potentially enormous decimal scale.
    let digits = u64::from(precision.unsigned_abs());
    if (mode.nearest() || mode.rounds_toward_zero(negative)) && u64::from(magnitude_bits(number)) < digits.wrapping_mul(3) {
        return Ok(zero);
    }
    round_decimal_fraction(env, number, Value::from_fixnum(1), precision, mode, native_exception)
}

/// # Safety
///
/// The receiver must be a live Integer, the mode must be valid, and the
/// environment and both writable outcome slots must remain live.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_rounding(
    env: *mut c_void, number: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_rounding(env, number, precision, mode, native_exception), payload) }
}
