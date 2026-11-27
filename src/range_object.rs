use crate::{
    array_object::ArrayHandle, bsearch, numeric_double,
    compare_elements, comparison_sign, elements_equal, format_append, format_fragment, format_start, nat_rust_visit_value,
    object::{nat_rust_value_type, FLOAT, INTEGER, RANGE, RATIONAL, STRING, SYMBOL, TIME},
    read_outcome, read_value_outcome, string_object::iterate_string_range, with_comparison, with_inspection, write_outcome, write_value_outcome,
    Block, Comparison, RecursionFrame, RubyResult, Status, Value,
};
use core::{cmp::Ordering, ffi::c_void, ptr::null_mut};

type RangeOperation = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut u64) -> Status;

#[repr(C)]
#[derive(Clone, Copy)]
struct RangeBounds {
    begin: Value,
    end: Value,
    exclusive: bool,
    initialized: bool,
}

// A Range is an object header followed by its RangeBounds. Rust lays the
// object out itself; there's no C++ class.
const RANGE_BOUNDS_OFFSET: usize = 48;
const RANGE_SIZE: usize = RANGE_BOUNDS_OFFSET + core::mem::size_of::<RangeBounds>();

/// The bounds of a Range, for native callers that read them with the
/// `nat_rust_read_range_*` functions.
#[no_mangle]
extern "C" fn nat_rust_range_bounds(range: Value) -> *mut RangeBounds {
    (range.to_bits() as *mut u8).wrapping_add(RANGE_BOUNDS_OFFSET).cast()
}

fn allocate_range(klass: *mut c_void, bounds: RangeBounds, native_exception: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, RANGE, RANGE_SIZE, native_exception)?;
    let range = Value::from_bits(cell as u64);
    unsafe { nat_rust_range_bounds(range).write(bounds) };
    Ok(range)
}

/// Range.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_range(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let bounds = RangeBounds { begin: Value::NIL, end: Value::NIL, exclusive: false, initialized: false };
    unsafe { write_value_outcome(allocate_range(klass.to_bits() as *mut c_void, bounds, native_exception), payload) }
}

/// A copy of a Range, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Range and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_range_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let copy = allocate_range(core::ptr::null_mut(), unsafe { nat_rust_range_bounds(source).read() }, native_exception)?;
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(copy.to_bits() as *const c_void),
                crate::object::object_header(source.to_bits() as *const c_void),
            )
        };
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// A new frozen Range, for range literals and native callers.
///
/// # Safety
///
/// The environment and endpoints must stay live across Ruby comparison, and
/// the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_range(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        validate_bounds(env, begin, end, native_exception)?;
        let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Range) };
        let range = allocate_range(klass, RangeBounds { begin, end, exclusive, initialized: true }, native_exception)?;
        unsafe { crate::object::nat_rust_freeze_object_data(crate::object::object_header(range.to_bits() as *const c_void)) };
        Ok(range)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let bounds = unsafe { nat_rust_range_bounds(Value::from_bits(object as u64)).read() };
    let status = unsafe { nat_rust_visit_value(visitor, bounds.begin, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, bounds.end, native_exception, payload) }
}

pub(crate) fn range_endpoints(value: Value) -> Option<(Value, Value, bool)> {
    if unsafe { nat_rust_value_type(value) } != RANGE {
        return None;
    }
    let bounds = unsafe { nat_rust_range_bounds(value).read() };
    Some((bounds.begin, bounds.end, bounds.exclusive))
}

#[no_mangle]
unsafe extern "C" fn nat_rust_read_range_begin(bounds: *const RangeBounds) -> Value {
    unsafe { (*bounds).begin }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_read_range_end(bounds: *const RangeBounds) -> Value {
    unsafe { (*bounds).end }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_read_range_exclusive(bounds: *const RangeBounds) -> bool {
    unsafe { (*bounds).exclusive }
}

fn validate_bounds(env: *mut c_void, begin: Value, end: Value, native_exception: *mut c_void) -> RubyResult<()> {
    if !begin.is_nil() && !end.is_nil()
        && compare_elements(env, native_exception, begin, end, Comparison::Order)?.is_nil()
    {
        return range_error(env, RangeErrorKind::BadBounds, native_exception).map(|_| ());
    }
    Ok(())
}

/// # Safety
///
/// The range storage and the incoming values must stay live across
/// comparison. No Rust reference into the bounds spans the Ruby call.
#[no_mangle]
unsafe extern "C" fn nat_rust_initialize_range_bounds(
    env: *mut c_void, bounds: *mut RangeBounds, begin: Value, end: Value, exclusive: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let check = || {
            if unsafe { (*bounds).initialized } {
                return range_error(env, RangeErrorKind::AlreadyInitialized, native_exception).map(|_| ());
            }
            Ok(())
        };
        check()?;
        validate_bounds(env, begin, end, native_exception)?;
        // A user comparison can reenter initialization.
        check()?;
        unsafe { bounds.write(RangeBounds { begin, end, exclusive, initialized: true }) };
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

/// # Safety
///
/// The receiver and other value must stay live across Ruby comparison.
/// The recursion slot belongs to the active fiber.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_range(
    env: *mut c_void, receiver: Value, other: Value, strict: bool, slot: *mut *const RecursionFrame,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if receiver.to_bits() == other.to_bits() {
            return Ok(Value::from_bool(true));
        }
        if unsafe { nat_rust_value_type(other) } != RANGE {
            return Ok(Value::from_bool(false));
        }
        let left = unsafe { nat_rust_range_bounds(receiver).read() };
        let right = unsafe { nat_rust_range_bounds(other).read() };
        let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
        let equal = |a, b| elements_equal(env, native_exception, a, b, comparison);
        unsafe {
            with_comparison(slot, receiver.to_bits() as *mut c_void, other.to_bits() as *mut c_void, comparison, |recursive| {
                Ok(Value::from_bool(recursive || (equal(left.begin, right.begin)? && equal(left.end, right.end)?
                    && left.exclusive == right.exclusive)))
            })
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn render_range(
    env: *mut c_void, begin: Value, end: Value, exclusive: bool, inspect: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if inspect && begin.is_nil() && end.is_nil() {
        return format_start(if exclusive { c"nil...nil" } else { c"nil..nil" }, native_exception);
    }
    let display = |value: Value| {
        if inspect && value.is_nil() { Ok(Value::NIL) } else { format_fragment(env, value, inspect, native_exception) }
    };
    let left = display(begin)?;
    let right = display(end)?;
    let output = format_start(c"", native_exception)?;
    format_append(output, left, if exclusive { c"..." } else { c".." }, native_exception)?;
    format_append(output, right, c"", native_exception)?;
    Ok(output)
}

/// # Safety
///
/// The receiver, endpoints and environment must be live across Ruby calls.
/// The recursion slot belongs to the current fiber.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_format(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool, inspect: bool,
    slot: *mut *const RecursionFrame, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let render = || render_range(env, begin, end, exclusive, inspect, native_exception);
    let outcome = if inspect {
        unsafe {
            with_inspection(slot, receiver.to_bits() as *mut c_void, |recursive| {
                if recursive {
                    format_start(if exclusive { c"(... ... ...)" } else { c"(... .. ...)" }, native_exception)
                } else {
                    render()
                }
            })
        }
    } else {
        render()
    };
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

#[derive(Clone, Copy)]
enum RangeErrorKind {
    EndlessArray,
    BeginlessFirst,
    NegativeCount,
    UnboundedInclude,
    ZeroStep,
    NegativeStep,
    BadBounds,
    AlreadyInitialized,
    EndlessLast,
    NegativeLastCount,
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

pub(crate) fn integer_order(left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Ordering> {
    if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
        return Ok(left.cmp(&right));
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_range_integer_order(left, right, native_exception, &mut detail) };
    let result = read_outcome(status, detail)?;
    Ok((result as i64).cmp(&0))
}

pub(crate) fn next_integer(value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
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
        crate::block::sized_enumerator(env, receiver, c"each", &[], Some(range_size_block), Value::NIL, native_exception)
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
        let count = crate::integer_methods::integer_to_i64(env, count, native_exception)?;
        if count < 0 {
            return range_error(env, RangeErrorKind::NegativeCount, native_exception);
        }
        collect_range(env, begin, end, exclusive, Some(count as usize), native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn subtract_offset(value: Value, offset: i64, native_exception: *mut c_void) -> RubyResult<Value> {
    if let Some(difference) = value.as_fixnum().and_then(|number| number.checked_sub(offset)) {
        if ((i64::MIN >> 1)..=(i64::MAX >> 1)).contains(&difference) {
            return Ok(Value::from_fixnum(difference));
        }
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_range_subtract_offset(value, offset, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn last_integers(env: *mut c_void, bounds: RangeBounds, count: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let count = crate::integer_methods::integer_to_i64(env, count, native_exception)?;
    if count < 0 {
        return range_error(env, RangeErrorKind::NegativeLastCount, native_exception);
    }
    if count == 0 || integer_order(bounds.begin, bounds.end, native_exception)? == Ordering::Greater {
        return Ok(ArrayHandle::create(0, native_exception)?.1);
    }

    let last = subtract_offset(bounds.end, i64::from(bounds.exclusive), native_exception)?;
    let mut first = subtract_offset(last, count.wrapping_sub(1), native_exception)?;
    if integer_order(first, bounds.begin, native_exception)? == Ordering::Less {
        first = bounds.begin;
    }
    collect_range(env, first, last, false, None, native_exception)
}

/// # Safety
///
/// The environment, range, and supplied count must stay live across Ruby
/// calls. The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_last(
    env: *mut c_void, receiver: Value, count: Value, has_count: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let bounds = unsafe { nat_rust_range_bounds(receiver).read() };
    let outcome = (|| {
        if bounds.end.is_nil() {
            return range_error(env, RangeErrorKind::EndlessLast, native_exception);
        }
        if !has_count {
            return Ok(bounds.end);
        }
        let integer_bounds = unsafe { nat_rust_value_type(bounds.begin) == INTEGER && nat_rust_value_type(bounds.end) == INTEGER };
        if integer_bounds {
            return last_integers(env, bounds, count, native_exception);
        }

        let array = collect_range(env, bounds.begin, bounds.end, bounds.exclusive, None, native_exception)?;
        let mut detail = 0;
        let status = unsafe { nat_rust_range_array_last(env, array, count, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, range, and optional block must stay live across Ruby
/// calls. The caller provides initialized, writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_bsearch(
    env: *mut c_void, receiver: Value, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let RangeBounds { begin, end, exclusive, .. } = unsafe { nat_rust_range_bounds(receiver).read() };
    let outcome = (|| {
        let begin_type = unsafe { nat_rust_value_type(begin) };
        let end_type = unsafe { nat_rust_value_type(end) };
        let valid_bound = |value: Value, ty| value.is_nil() || matches!(ty, INTEGER | FLOAT);
        if !valid_bound(begin, begin_type) || !valid_bound(end, end_type) || (begin.is_nil() && end.is_nil()) {
            return range_operation(nat_rust_range_bsearch_type_error, env, begin, native_exception);
        }
        if block.is_null() {
            return crate::block::sized_enumerator(env, receiver, c"bsearch", &[], None, Value::NIL, native_exception);
        }

        let mut block = unsafe { Block::new(env, block, native_exception) };
        if begin_type != FLOAT && end_type != FLOAT {
            return bsearch::integer_range(begin, end, exclusive, &mut block);
        }

        let left = if begin.is_nil() { f64::NEG_INFINITY } else { numeric_double(env, begin, native_exception)? };
        let right = if end.is_nil() { f64::INFINITY } else { numeric_double(env, end, native_exception)? };
        bsearch::float_range(left, right, exclusive, &mut block)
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

fn arithmetic_step(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool,
    step: Value, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    if compare_elements(env, native_exception, step, zero, Comparison::Equal)?.is_true() {
        return range_error(env, RangeErrorKind::ZeroStep, native_exception);
    }
    let mut detail = 0;
    let method = current_method_name(env, native_exception)?;
    let status = unsafe { nat_rust_new_arithmetic_sequence(env, method, begin, end, step, exclusive, native_exception, &mut detail) };
    let sequence = read_value_outcome(status, detail)?;
    if block.is_null() {
        return Ok(sequence);
    }
    let status = unsafe { nat_rust_range_each_sequence(env, sequence, block, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    Ok(receiver)
}

/// # Safety
///
/// The environment, receiver, endpoints, step, and optional block must
/// stay live across Ruby calls. The caller supplies writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_range_step(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, exclusive: bool,
    mut step: Value, native_block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let numeric = |value| matches!(unsafe { nat_rust_value_type(value) }, INTEGER | FLOAT);
        if !step.is_nil() && !numeric(step) {
            step = range_operation(nat_rust_range_coerce_step, env, step, native_exception)?;
        }
        if numeric(begin) || numeric(end) {
            return arithmetic_step(env, receiver, begin, end, exclusive, step, native_block, native_exception);
        }

        if step.is_nil() {
            step = Value::from_fixnum(1);
        }
        let mut detail = 0;
        if native_block.is_null() {
            let name = current_method_name(env, native_exception)?;
            let method = crate::send_with_arguments(env, name, c"to_sym", &[], native_exception)?;
            return crate::send_with_arguments(env, receiver, c"enum_for", &[method, step], native_exception);
        }
        let zero = Value::from_fixnum(0);
        if range_operation(nat_rust_range_step_negative, env, step, native_exception)?.is_true() {
            return range_error(env, RangeErrorKind::NegativeStep, native_exception);
        }
        let float_step = unsafe { nat_rust_value_type(step) } == FLOAT;
        let status = unsafe { nat_rust_range_step_stride(env, begin, step, float_step, native_exception, &mut detail) };
        let stride = read_value_outcome(status, detail)?;
        let single = stride.as_fixnum() == Some(0);
        let mut phase = zero;
        let mut block = unsafe { Block::new(env, native_block, native_exception) };
        iterate_range(env, begin, end, exclusive, native_exception, |item| {
            if phase.as_fixnum() == Some(0) {
                block.run(&[item])?;
                if single {
                    return Ok(Some(Value::NIL));
                }
            }
            phase = next_integer(phase, native_exception)?;
            if integer_order(phase, stride, native_exception)? == Ordering::Equal {
                phase = zero;
            }
            Ok(None)
        })?;
        Ok(receiver)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

fn bounds(range: Value) -> RangeBounds {
    unsafe { nat_rust_range_bounds(range).read() }
}

fn outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn optional(args: &crate::rust_method::MethodArgs) -> (Value, bool) {
    if args.len() > 0 { (args.get(0), true) } else { (Value::NIL, false) }
}

crate::rust_method::rust_method!(nat_rust_range_initialize, |env, range, args, _, _, ne| {
    crate::assert_not_frozen(env, range, ne)?;
    let exclusive = args.len() > 2 && args.get(2).is_truthy();
    let range_bounds = nat_rust_range_bounds(range);
    let mut detail = 0;
    let status = unsafe { nat_rust_initialize_range_bounds(env, range_bounds, args.get(0), args.get(1), exclusive, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    let class = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Range) };
    if crate::object::real_class(range).to_bits() == class as u64 {
        unsafe { crate::object::nat_rust_freeze_object_data(crate::object::object_header(range.to_bits() as *const c_void)) };
    }
    Ok(range)
});
crate::rust_method::rust_method!(nat_rust_range_begin, |_, range, _, _, _, _| Ok(bounds(range).begin));
crate::rust_method::rust_method!(nat_rust_range_end, |_, range, _, _, _, _| Ok(bounds(range).end));
crate::rust_method::rust_method!(nat_rust_range_exclude_end_p, |_, range, _, _, _, _| Ok(Value::from_bool(bounds(range).exclusive)));
crate::rust_method::rust_method!(nat_rust_range_to_a_method, |env, range, _, _, _, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    outcome(|payload| unsafe { nat_rust_range_to_a(env, begin, end, exclusive, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_each_method, |env, range, _, _, block, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    outcome(|payload| unsafe { nat_rust_range_each(env, range, begin, end, exclusive, block, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_first_method, |env, range, args, _, _, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    let (count, has_count) = optional(&args);
    outcome(|payload| unsafe { nat_rust_range_first(env, begin, end, exclusive, count, has_count, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_last_method, |env, range, args, _, _, ne| {
    let (count, has_count) = optional(&args);
    outcome(|payload| unsafe { nat_rust_range_last(env, range, count, has_count, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_include_method, |env, range, args, _, _, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    outcome(|payload| unsafe { nat_rust_range_include(env, range, begin, end, exclusive, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_inspect, |env, range, _, _, _, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    let slot = unsafe { nat_rust_fiber_recursion_slot() }.cast::<*const RecursionFrame>();
    outcome(|payload| unsafe { nat_rust_range_format(env, range, begin, end, exclusive, true, slot, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_to_s, |env, range, _, _, _, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    let slot = unsafe { nat_rust_fiber_recursion_slot() }.cast::<*const RecursionFrame>();
    outcome(|payload| unsafe { nat_rust_range_format(env, range, begin, end, exclusive, false, slot, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_eq, |env, range, args, _, _, ne| {
    let slot = unsafe { nat_rust_fiber_recursion_slot() }.cast::<*const RecursionFrame>();
    outcome(|payload| unsafe { nat_rust_compare_range(env, range, args.get(0), false, slot, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_eql, |env, range, args, _, _, ne| {
    let slot = unsafe { nat_rust_fiber_recursion_slot() }.cast::<*const RecursionFrame>();
    outcome(|payload| unsafe { nat_rust_compare_range(env, range, args.get(0), true, slot, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_bsearch_method, |env, range, _, _, block, ne| {
    outcome(|payload| unsafe { nat_rust_range_bsearch(env, range, block, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_range_step_method, |env, range, args, _, block, ne| {
    let RangeBounds { begin, end, exclusive, .. } = bounds(range);
    let (step, _) = optional(&args);
    outcome(|payload| unsafe { nat_rust_range_step(env, range, begin, end, exclusive, step, block, ne, payload) })
});

// Callbacks the range algorithms use; they share the native operation ABI.

type Ne = *mut c_void;

fn class_name(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<Value> {
    let class = crate::send_with_arguments(env, value, c"class", &[], ne)?;
    crate::send_with_arguments(env, class, c"inspect", &[], ne)
}

fn raise_with<T>(env: *mut c_void, class: &core::ffi::CStr, message: Value, ne: Ne) -> RubyResult<T> {
    let class = crate::top_level_constant(env, class, ne)?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }?;
    extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

// "<prefix><class><suffix>" as a TypeError.
fn class_type_error<T>(env: *mut c_void, prefix: &core::ffi::CStr, value: Value, suffix: &core::ffi::CStr, ne: Ne) -> RubyResult<T> {
    let message = format_start(prefix, ne)?;
    crate::send_with_arguments(env, message, c"<<", &[class_name(env, value, ne)?], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[format_start(suffix, ne)?], ne)?;
    raise_with(env, c"TypeError", message, ne)
}

unsafe extern "C" fn nat_rust_range_integer_order(left: Value, right: Value, _: Ne, payload: *mut u64) -> Status {
    let order = match crate::integer_methods::compare_integers(left, right) {
        Ordering::Less => -1i64,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    unsafe { crate::write_outcome(Ok(order as u64), payload) }
}

unsafe extern "C" fn nat_rust_range_subtract_offset(value: Value, offset: i64, ne: Ne, payload: *mut u64) -> Status {
    let outcome = crate::integer_methods::IntegerArithmetic::Subtract.integral(value, Value::from_fixnum(offset), ne);
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_next_integer(value: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = crate::integer_methods::IntegerArithmetic::Add.integral(value, Value::from_fixnum(1), ne);
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_array_last(env: *mut c_void, array: Value, count: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, array, c"last", &[count], ne), payload) }
}

unsafe extern "C" fn nat_rust_range_bsearch_type_error(env: *mut c_void, begin: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = class_type_error::<Value>(env, c"can't do binary search for ", begin, c"", ne);
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_check_successor(env: *mut c_void, value: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = (|| {
        if !crate::responds_to(env, value, c"succ", ne)? {
            return class_type_error(env, c"can't iterate from ", value, c"", ne);
        }
        Ok(Value::from_fixnum(0))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_successor(env: *mut c_void, value: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, value, c"succ", &[], ne), payload) }
}

unsafe extern "C" fn nat_rust_range_symbol_to_string(env: *mut c_void, value: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, value, c"to_s", &[], ne), payload) }
}

unsafe extern "C" fn nat_rust_range_string_to_symbol(env: *mut c_void, value: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, value, c"to_sym", &[], ne), payload) }
}

unsafe extern "C" fn nat_rust_range_cover(env: *mut c_void, receiver: Value, argument: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, receiver, c"cover?", &[argument], ne), payload) }
}

unsafe extern "C" fn nat_rust_range_is_numeric(env: *mut c_void, argument: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = (|| {
        let numeric = crate::top_level_constant(env, c"Numeric", ne)?;
        crate::send_with_arguments(env, argument, c"is_a?", &[numeric], ne).map(|value| Value::from_bool(value.is_truthy()))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_coerce_step(env: *mut c_void, value: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = (|| {
        if !crate::responds_to(env, value, c"coerce", ne)? {
            return class_type_error(env, c"no implicit conversion of ", value, c" into Integer", ne);
        }
        let pair = crate::send_with_arguments(env, value, c"coerce", &[Value::from_fixnum(0)], ne)?;
        let pair = crate::value::coerce_value(env, pair, crate::value::ValueConversion::Array, ne)?;
        crate::send_with_arguments(env, pair, c"last", &[], ne)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn nat_rust_range_each_sequence(env: *mut c_void, sequence: Value, block: *mut c_void, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_block(env, sequence, c"each", &[], block, ne), payload) }
}

unsafe extern "C" fn nat_rust_range_step_negative(env: *mut c_void, step: Value, ne: Ne, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_operation(env, step, c"<", Value::from_fixnum(0), ne), payload) }
}

unsafe extern "C" fn nat_rust_range_step_stride(
    env: *mut c_void, begin: Value, step: Value, float_step: bool, ne: Ne, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if float_step {
            let message = format_start(c"no implicit conversion to float from ", ne)?;
            let name = crate::send_with_arguments(env, class_name(env, begin, ne)?, c"downcase", &[], ne)?;
            crate::send_with_arguments(env, message, c"<<", &[name], ne)?;
            return raise_with(env, c"TypeError", message, ne);
        }
        let stride = crate::value::coerce_value(env, step, crate::value::ValueConversion::Integer, ne)?;
        crate::send_with_arguments(env, stride, c"abs", &[], ne)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_range_error(env: *mut c_void, error: RangeErrorKind, ne: Ne, payload: *mut u64) -> Status {
    let (class, message): (&core::ffi::CStr, &core::ffi::CStr) = match error {
        RangeErrorKind::EndlessArray => (c"RangeError", c"cannot convert endless range to an array"),
        RangeErrorKind::BeginlessFirst => (c"RangeError", c"cannot get the first element of beginless range"),
        RangeErrorKind::NegativeCount => (c"ArgumentError", c"negative array size (or size too big)"),
        RangeErrorKind::UnboundedInclude => (c"TypeError", c"cannot determine inclusion in beginless/endless ranges"),
        RangeErrorKind::ZeroStep => (c"ArgumentError", c"step can't be 0"),
        RangeErrorKind::NegativeStep => (c"ArgumentError", c"step can't be negative"),
        RangeErrorKind::BadBounds => (c"ArgumentError", c"bad value for range"),
        RangeErrorKind::AlreadyInitialized => (c"NameError", c"'initialize' called twice"),
        RangeErrorKind::EndlessLast => (c"RangeError", c"cannot get the last element of endless range"),
        RangeErrorKind::NegativeLastCount => (c"ArgumentError", c"negative array size"),
    };
    let outcome = crate::integer_methods::integer_error::<Value>(env, class, message, ne);
    unsafe { write_value_outcome(outcome, payload) }
}

// Range#each's enumerator size: the length of the range's elements.
unsafe extern "C" fn range_size_block(env: *mut c_void, range: Value, _: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let Some((begin, end, exclusive)) = range_endpoints(range) else { return Ok(Value::NIL) };
        let mut detail = 0;
        let status = unsafe { nat_rust_range_to_a(env, begin, end, exclusive, native_exception, &mut detail) };
        let array = read_value_outcome(status, detail)?;
        Ok(Value::from_nonnegative_fixnum(crate::array_object::ArrayHandle::from_value(array).map_or(0, |handle| handle.len())))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn nat_rust_new_arithmetic_sequence(
        env: *mut c_void, method: Value, begin: Value, end: Value, step: Value, exclusive: bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_method_text(method: *const c_void, kind: u8, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

// The name of the method running in `env` (step or %), as a String.
fn current_method_name(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let method = unsafe { crate::env::nat_rust_env_current_method(env) };
    let mut detail = 0;
    let status = unsafe { nat_rust_method_text(method, 0, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}
