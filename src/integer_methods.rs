use crate::{
    arithmetic_sequence_object::finite_float_count,
    float_object::{box_float, float_domain_error, float_operand, float_to_integer, numeric_float},
    read_outcome, read_value_outcome, write_value_outcome, Block, RubyResult, Status, Value,
};
use core::cmp::Ordering;
use core::ffi::c_void;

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
    fn nat_rust_compare_iteration_integers(left: Value, right: Value) -> i32;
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
    unsafe { nat_rust_compare_iteration_integers(left, right) }.cmp(&0)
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
