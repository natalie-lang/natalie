use crate::{
    array_object::ArrayHandle,
    compare_elements, comparison_sign,
    object::{nat_rust_value_type, FLOAT, INTEGER, RATIONAL, STRING, SYMBOL, TIME},
    read_outcome, read_value_outcome, string_object::iterate_string_range, write_value_outcome,
    Block, Comparison, RubyResult, Status, Value,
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
    fn nat_rust_range_error(env: *mut c_void, error: RangeErrorKind, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_each_enumerator(env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_cover(env: *mut c_void, receiver: Value, argument: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_range_is_numeric(env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_array_index_to_i64(env: *mut c_void, index: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

// Keep these discriminants in sync with range_object.cpp.
#[repr(u8)]
enum RangeErrorKind {
    EndlessArray,
    BeginlessFirst,
    NegativeCount,
    UnboundedInclude,
}

fn range_error(env: *mut c_void, error: RangeErrorKind, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_range_error(env, error, native_exception, &mut detail) };
    read_value_outcome(status, detail)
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

fn collect_range(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, mut count: Option<usize>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(count.unwrap_or(0), native_exception)?;
    iterate_range(env, begin, end, exclusive, native_exception, |item| {
        if let Some(remaining) = &mut count {
            if *remaining == 0 {
                return Ok(Some(Value::NIL));
            }
            *remaining = remaining.wrapping_sub(1);
        }
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(array, item, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        Ok(None)
    })?;
    Ok(array)
}

/// # Safety
///
/// The environment and endpoints must stay live throughout traversal.
/// The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_to_a(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = if end.is_nil() {
        range_error(env, RangeErrorKind::EndlessArray, native_exception)
    } else {
        collect_range(env, begin, end, exclusive, None, native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The receiver, environment, endpoints, and optional block must be live
/// across calls. The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_each(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = if block.is_null() {
        range_operation(nat_rust_range_each_enumerator, env, receiver, native_exception)
    } else {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        iterate_range(env, begin, end, exclusive, native_exception, |item| {
            block.run(&[item])?;
            Ok(None)
        }).map(|_| receiver)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, endpoints, and supplied count must stay live across
/// Ruby calls. The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_first(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, count: Value, has_count: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if begin.is_nil() {
            return range_error(env, RangeErrorKind::BeginlessFirst, native_exception);
        }
        if !has_count {
            return Ok(begin);
        }
        let mut detail = 0;
        let status = unsafe { nat_rust_array_index_to_i64(env, count, native_exception, &mut detail) };
        let count = read_outcome(status, detail)? as i64;
        if count < 0 {
            return range_error(env, RangeErrorKind::NegativeCount, native_exception);
        }
        collect_range(env, begin, end, exclusive, Some(count as usize), native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn range_includes(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool, candidate: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let begin_type = unsafe { nat_rust_value_type(begin) };
    let end_type = unsafe { nat_rust_value_type(end) };
    if begin_type == INTEGER && end_type == INTEGER && unsafe { nat_rust_value_type(candidate) } == INTEGER {
        if integer_order(begin, candidate, native_exception)? == Ordering::Greater {
            return Ok(Value::from_bool(false));
        }
        let upper = integer_order(candidate, end, native_exception)?;
        return Ok(Value::from_bool(upper == Ordering::Less || (upper == Ordering::Equal && !exclusive)));
    }

    let numeric = |kind| matches!(kind, INTEGER | FLOAT | RATIONAL);
    if begin.is_nil() && end.is_nil() {
        if unsafe { nat_rust_value_type(candidate) } == TIME
            || range_operation(nat_rust_range_is_numeric, env, candidate, native_exception)?.is_truthy()
        {
            return Ok(Value::from_bool(true));
        }
        return range_error(env, RangeErrorKind::UnboundedInclude, native_exception);
    }
    let numeric_bounds = (begin.is_nil() || numeric(begin_type)) && (end.is_nil() || numeric(end_type));
    if numeric_bounds || begin_type == TIME || end_type == TIME {
        let mut detail = 0;
        let status = unsafe { nat_rust_range_cover(env, receiver, candidate, native_exception, &mut detail) };
        return read_value_outcome(status, detail).map(|value| Value::from_bool(value.is_truthy()));
    }
    if begin.is_nil() || end.is_nil() {
        return range_error(env, RangeErrorKind::UnboundedInclude, native_exception);
    }

    if !(matches!(begin_type, STRING | SYMBOL) && begin_type == end_type) {
        let order = compare_elements(env, native_exception, candidate, begin, Comparison::Order)?;
        if order.as_fixnum() == Some(-1) {
            return Ok(Value::from_bool(false));
        }
    }
    let matched = iterate_range(env, begin, end, exclusive, native_exception, |item| {
        let equal = compare_elements(env, native_exception, candidate, item, Comparison::Equal)?;
        Ok(equal.is_truthy().then_some(item))
    })?;
    Ok(Value::from_bool(matched.is_some()))
}

/// # Safety
///
/// The environment, receiver, endpoints and candidate must stay live across
/// Ruby calls. The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_include(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool, candidate: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = range_includes(env, receiver, begin, end, exclusive, candidate, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}
