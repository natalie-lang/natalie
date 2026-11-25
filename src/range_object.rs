use crate::{
    compare_elements, comparison_sign,
    object::{nat_rust_value_type, INTEGER, STRING, SYMBOL},
    read_outcome, read_value_outcome, string_object::iterate_string_range, write_value_outcome,
    Comparison, RubyResult, Status, Value,
};
use core::{cmp::Ordering, ffi::c_void, ptr::null_mut};

type RangeVisitor = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut u64, *mut bool) -> Status;
type RangeOperation = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut u64) -> Status;

extern "C" {
    fn nat_rust_range_integer_order(left: Value, right: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_next_integer(value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_check_successor(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_successor(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_symbol_to_string(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_string_to_symbol(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn range_operation(operation: RangeOperation, env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { operation(env, value, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn integer_order(left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Ordering> {
    if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
        return Ok(left.cmp(&right));
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_range_integer_order(left, right, native_exception, &mut detail) };
    let result = read_outcome(status, detail)?;
    Ok((result as i64).cmp(&0))
}

fn next_integer(value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if let Some(number) = value.as_fixnum() {
        // One bit of the tagged word identifies an immediate Integer.
        if number < (i64::MAX >> 1) {
            return Ok(Value::from_fixnum(number.wrapping_add(1)));
        }
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_range_next_integer(value, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn iterate_range(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, native_exception: *mut c_void,
    mut visit: impl FnMut(Value) -> RubyResult<Option<Value>>,
) -> RubyResult<Option<Value>> {
    let begin_type = unsafe { nat_rust_value_type(begin) };
    let end_type = unsafe { nat_rust_value_type(end) };
    let integer = begin_type == INTEGER;
    if !integer {
        range_operation(nat_rust_range_check_successor, env, begin, native_exception)?;
    }
    let bounded = !end.is_nil();
    if matches!(begin_type, STRING | SYMBOL) && (!bounded || begin_type == end_type) {
        let symbol = begin_type == SYMBOL;
        let as_string = |value: Value| -> RubyResult<*mut c_void> {
            let value = if symbol { range_operation(nat_rust_range_symbol_to_string, env, value, native_exception)? } else { value };
            Ok(value.to_bits() as *mut c_void)
        };
        let start = as_string(begin)?;
        let stop = if bounded { as_string(end)? } else { null_mut() };
        return iterate_string_range(env, start, stop, exclusive, native_exception, |value| {
            let item = if symbol { range_operation(nat_rust_range_string_to_symbol, env, value, native_exception)? } else { value };
            visit(item)
        });
    }

    let mut item = begin;
    loop {
        let order = if !bounded {
            Ordering::Less
        } else if integer && end_type == INTEGER {
            integer_order(item, end, native_exception)?
        } else {
            let comparison = compare_elements(env, native_exception, item, end, Comparison::Order)?;
            if comparison.is_nil() {
                break;
            }
            comparison_sign(env, comparison, native_exception)?.cmp(&0)
        };
        if order == Ordering::Greater || (exclusive && order == Ordering::Equal) {
            break;
        }
        if let Some(stop) = visit(item)? {
            return Ok(Some(stop));
        }
        if order == Ordering::Equal {
            break;
        }
        item = if integer {
            next_integer(item, native_exception)?
        } else {
            range_operation(nat_rust_range_successor, env, item, native_exception)?
        };
    }
    Ok(None)
}

/// # Safety
///
/// The endpoint values, environment, visitor, and its context must be live
/// across callbacks. The caller provides initialized writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_iterate_range(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, context: *mut c_void, visit: RangeVisitor,
    native_exception: *mut c_void, payload: *mut u64, stopped: *mut bool,
) -> Status {
    let outcome = iterate_range(env, begin, end, exclusive, native_exception, |value| {
        let mut stop = false;
        let mut detail = 0;
        let status = unsafe { visit(context, value, native_exception, &mut detail, &mut stop) };
        read_value_outcome(status, detail).map(|value| stop.then_some(value))
    }).map(|result| {
        unsafe { stopped.write(result.is_some()) };
        result.unwrap_or(Value::NIL)
    });
    unsafe { write_value_outcome(outcome, payload) }
}
