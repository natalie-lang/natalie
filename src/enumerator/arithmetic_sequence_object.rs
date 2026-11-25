use crate::{
    compare_elements,
    object::{nat_rust_value_type, FLOAT},
    range_object::{integer_order, next_integer},
    read_value_outcome, write_value_outcome, Block, Comparison, RubyResult, Status, Value,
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
}

extern "C" {
    fn nat_rust_progression_operation(
        env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn progression_operation(
    env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_operation(env, receiver, argument, operation, native_exception, &mut detail) };
    read_value_outcome(status, detail)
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
