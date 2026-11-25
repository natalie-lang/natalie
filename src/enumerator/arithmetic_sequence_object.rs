use crate::{
    compare_elements,
    object::{nat_rust_value_type, FLOAT, INTEGER},
    range_object::{integer_order, next_integer},
    read_outcome, read_value_outcome, write_value_outcome, Block, Comparison, RubyResult, Status, Value,
};
use core::{cmp::Ordering, ffi::c_void};

// The native bridge supplies the original endpoints and the cached count.
#[repr(C)]
#[derive(Clone, Copy)]
struct ArithmeticProgression {
    begin: Value,
    end: Value,
    step: Value,
    count: Value,
    ascending: bool,
}

// Keep these discriminants in sync with arithmetic_sequence_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum ProgressionOperation {
    Add,
    Multiply,
    Greater,
    Less,
    Infinite,
    Float,
    Yield,
    Subtract,
    Divide,
    Floor,
    ToInteger,
    IntegerDifference,
    IntegerQuotient,
    IntegerRemainder,
}

extern "C" {
    fn nat_rust_progression_operation(
        env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_progression_cached(
        env: *mut c_void, sequence: *mut c_void, direction: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_progression_double(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_progression_box(
        env: *mut c_void, value: f64, integer: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    #[link_name = "floor"]
    fn floor_double(value: f64) -> f64;
}

fn progression_operation(
    env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_operation(env, receiver, argument, operation, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn cached_progression(
    env: *mut c_void, sequence: *mut c_void, direction: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_cached(env, sequence, direction, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn progression_double(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<f64> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_double(env, value, native_exception, &mut detail) };
    Ok(f64::from_bits(read_outcome(status, detail)?))
}

fn progression_box(env: *mut c_void, value: f64, integer: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_box(env, value, integer, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn finite_float_count(begin: f64, end: f64, step: f64, exclusive: bool) -> f64 {
    if step.is_infinite() {
        let in_order = if step > 0.0 { begin <= end } else { begin >= end };
        return f64::from(u8::from(in_order));
    }
    let span = end - begin;
    let estimate = span / step;
    if estimate < 0.0 || (estimate == 0.0 && exclusive) {
        return 0.0;
    }
    // Allow at most half an index of accumulated floating-point error.
    let error = (begin.abs() + end.abs() + span.abs()) / step.abs() * f64::EPSILON;
    let error = if error > 0.5 { 0.5 } else { error };
    let last_index = if exclusive {
        if estimate < 1.0 { 0.0 } else { unsafe { floor_double(estimate - error) } }
    } else {
        unsafe { floor_double(estimate + error) }
    };
    let next = (last_index + 1.0) * step + begin;
    let within_end = if begin < end {
        next < end || (!exclusive && next == end)
    } else if begin > end {
        next > end || (!exclusive && next == end)
    } else {
        false
    };
    last_index + 1.0 + f64::from(u8::from(within_end))
}

fn calculate_count(
    env: *mut c_void, sequence: *mut c_void, begin: Value, end: Value, step: Value, exclusive: bool,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    use ProgressionOperation::*;
    let op = |a, b, operation| progression_operation(env, a, b, operation, native_exception);
    let zero = Value::from_fixnum(0);
    if end.is_nil() || op(end, Value::NIL, Infinite)?.is_truthy() || op(begin, Value::NIL, Infinite)?.is_truthy() {
        return Ok(zero);
    }
    let ascending = cached_progression(env, sequence, true, native_exception)?.is_truthy();
    let comparison = if ascending { Greater } else { Less };
    if op(begin, end, comparison)?.is_truthy() {
        return Ok(zero);
    }

    let begin_type = unsafe { nat_rust_value_type(begin) };
    let end_type = unsafe { nat_rust_value_type(end) };
    let step_type = unsafe { nat_rust_value_type(step) };
    if begin_type == INTEGER && end_type == INTEGER && step_type == INTEGER {
        let span = op(end, begin, IntegerDifference)?;
        let quotient = op(span, step, IntegerQuotient)?;
        if !exclusive || op(span, step, IntegerRemainder)?.as_fixnum() != Some(0) {
            return next_integer(quotient, native_exception);
        }
        return Ok(quotient);
    }
    if begin_type == FLOAT || end_type == FLOAT || step_type == FLOAT {
        let begin = progression_double(env, begin, native_exception)?;
        let end = progression_double(env, end, native_exception)?;
        let step = progression_double(env, step, native_exception)?;
        let count = finite_float_count(begin, end, step, exclusive);
        return progression_box(env, count, true, native_exception);
    }

    // Other Ruby numerics retain their arithmetic and comparison methods.
    let step_float = op(step, Value::NIL, Float)?;
    if op(step_float, Value::NIL, Infinite)?.is_truthy() {
        return Ok(Value::from_fixnum(1));
    }
    let span = op(end, begin, Subtract)?;
    let mut quotient = op(span, step_float, Divide)?;
    let offset = op(quotient, step, Multiply)?;
    let position = op(begin, offset, Add)?;
    let one = Value::from_fixnum(1);
    if op(end, position, comparison)?.is_truthy() {
        quotient = op(quotient, one, Add)?;
    }
    let floor = op(quotient, Value::NIL, Floor)?;
    if compare_elements(env, native_exception, quotient, floor, Comparison::Equal)?.is_truthy() {
        quotient = op(quotient, Value::NIL, ToInteger)?;
    }
    if unsafe { nat_rust_value_type(quotient) } == INTEGER {
        return if exclusive { Ok(quotient) } else { next_integer(quotient, native_exception) };
    }
    let epsilon = progression_box(env, f64::EPSILON, false, native_exception)?;
    let error = op(quotient, epsilon, Multiply)?;
    let adjusted = op(quotient, error, Add)?;
    let floor = op(adjusted, Value::NIL, Floor)?;
    next_integer(floor, native_exception)
}

/// # Safety
///
/// The environment, sequence and values must remain live across callbacks.
/// The caller provides writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_calculate_progression_count(
    env: *mut c_void, sequence: *mut c_void, begin: Value, end: Value, step: Value, exclusive: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = calculate_count(env, sequence, begin, end, step, exclusive, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, sequence and values must remain live across callbacks.
/// The caller provides writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_arithmetic_sequence_size(
    env: *mut c_void, sequence: *mut c_void, begin: Value, end: Value, step: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        use ProgressionOperation::{Greater, Infinite, Less};
        let op = |a, b, operation| progression_operation(env, a, b, operation, native_exception);
        let infinite = |value| op(value, Value::NIL, Infinite).map(Value::is_truthy);
        let infinity = || progression_box(env, f64::INFINITY, false, native_exception);
        let zero = Value::from_fixnum(0);
        let one = Value::from_fixnum(1);
        if end.is_nil() {
            return if infinite(step)? { Ok(one) } else { infinity() };
        }
        let infinite_end = infinite(end)?;
        let infinite_begin = infinite(begin)?;
        if infinite_end || infinite_begin {
            let infinite_step = infinite(step)?;
            if infinite_end && infinite_begin
                && compare_elements(env, native_exception, begin, end, Comparison::Equal)?.is_truthy()
            {
                return if infinite_step { Ok(one) } else { progression_box(env, f64::NAN, true, native_exception) };
            }
            let ascending = cached_progression(env, sequence, true, native_exception)?.is_truthy();
            let comparison = if ascending { Greater } else { Less };
            if infinite_end {
                if !op(end, zero, comparison)?.is_truthy() {
                    return Ok(zero);
                }
                return if infinite_step { Ok(one) } else { infinity() };
            }
            if op(begin, zero, comparison)?.is_truthy() {
                return Ok(zero);
            }
            return if infinite_step { Ok(one) } else { infinity() };
        }
        cached_progression(env, sequence, false, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn iterate(
    env: *mut c_void, progression: ArithmeticProgression, native_exception: *mut c_void,
    mut visit: impl FnMut(Value) -> RubyResult<()>,
) -> RubyResult<()> {
    use ProgressionOperation::{Add, Float, Greater, Infinite, Less, Multiply};
    let ArithmeticProgression { mut begin, mut end, mut step, count, ascending } = progression;
    let operation = |receiver, argument, op| progression_operation(env, receiver, argument, op, native_exception);
    let comparison = if ascending { Greater } else { Less };
    let beyond = |value, bound| operation(value, bound, comparison).map(Value::is_truthy);
    let infinite = |value| operation(value, Value::NIL, Infinite).map(Value::is_truthy);
    let float = |value| operation(value, Value::NIL, Float);

    let zero = Value::from_fixnum(0);
    let mut unbounded = end.is_nil() || (infinite(end)? && beyond(end, zero)?);
    let is_float = |value| unsafe { nat_rust_value_type(value) } == FLOAT;
    if is_float(step) || is_float(begin) || is_float(end) {
        step = float(step)?;
        begin = float(begin)?;
        if !unbounded {
            end = float(end)?;
        }
    }
    if infinite(step)? {
        if end.is_nil() || !beyond(begin, end)? {
            visit(begin)?;
        }
        return Ok(());
    }
    if infinite(begin)? {
        if beyond(begin, zero)? || compare_elements(env, native_exception, begin, end, Comparison::Equal)?.is_truthy() {
            return Ok(());
        }
        unbounded = true;
    }

    let mut index = zero;
    while unbounded || integer_order(index, count, native_exception)? == Ordering::Less {
        let offset = operation(step, index, Multiply)?;
        let mut value = operation(offset, begin, Add)?;
        if !unbounded && beyond(value, end)? {
            value = end;
        }
        visit(value)?;
        index = next_integer(index, native_exception)?;
    }
    Ok(())
}

/// # Safety
///
/// The environment, progression values and selected Ruby destination
/// must stay live across calls. The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_iterate_arithmetic_sequence(
    env: *mut c_void, progression: *const ArithmeticProgression, block: *mut c_void, yielder: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let progression = unsafe { progression.read() };
    let outcome = if block.is_null() {
        iterate(env, progression, native_exception, |item| {
            progression_operation(env, yielder, item, ProgressionOperation::Yield, native_exception).map(|_| ())
        })
    } else {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        iterate(env, progression, native_exception, |item| block.run(&[item]).map(|_| ()))
    };
    unsafe { write_value_outcome(outcome.map(|_| Value::NIL), payload) }
}
