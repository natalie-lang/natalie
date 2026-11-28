use crate::{
    array_object::ArrayHandle,
    array_storage::MAX_CAPACITY,
    append_hash, box_hash, compare_elements, elements_equal, format_append, format_fragment, format_start, hash_as_i64, numeric_double,
    object::{nat_rust_value_type, ARITHMETIC_SEQUENCE, FLOAT, INTEGER},
    range_object::{integer_order, next_integer, render_range},
    read_outcome, read_value_outcome, value_hash, with_inspection, write_value_outcome,
    Block, Comparison, RecursionFrame, RubyResult, Status, Value, ORDERED_HASH_SEED,
};
use core::{cmp::Ordering, ffi::c_void};

/// # Safety
///
/// The receiver, method, endpoints, stride and environment must be live
/// across Ruby calls. The recursion slot belongs to the current fiber.
#[no_mangle]
unsafe extern "C" fn nat_rust_arithmetic_sequence_inspect(
    env: *mut c_void, receiver: Value, begin: Value, end: Value, step: Value, exclusive: bool, range_method: Value,
    slot: *mut *const RecursionFrame, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = unsafe {
        with_inspection(slot, receiver.to_bits() as *mut c_void, |recursive| {
            if recursive {
                return format_start(c"(...)", native_exception);
            }
            let display = |value| format_fragment(env, value, false, native_exception);
            if !range_method.is_nil() {
                let range = render_range(env, begin, end, exclusive, true, native_exception)?;
                let output = format_start(c"((", native_exception)?;
                format_append(output, range, c").", native_exception)?;
                if step.is_nil() {
                    format_append(output, range_method, c")", native_exception)?;
                } else {
                    format_append(output, range_method, c"(", native_exception)?;
                    format_append(output, display(step)?, c"))", native_exception)?;
                }
                return Ok(output);
            }

            let output = format_start(c"(", native_exception)?;
            format_append(output, display(begin)?, c".step(", native_exception)?;
            let ending = if step.is_nil() { c"))" } else { c", " };
            if end.is_nil() {
                format_append(output, Value::NIL, c"nil", native_exception)?;
                format_append(output, Value::NIL, ending, native_exception)?;
            } else {
                format_append(output, display(end)?, ending, native_exception)?;
            }
            if !step.is_nil() {
                format_append(output, display(step)?, c"))", native_exception)?;
            }
            Ok(output)
        })
    };
    unsafe { write_value_outcome(outcome, payload) }
}

#[repr(C)]
struct ProgressionIdentity {
    begin: Value,
    end: Value,
    step: Value,
    exclusive: bool,
}

// The argument must be an ArithmeticSequence.
unsafe fn progression_identity(sequence: Value) -> ProgressionIdentity {
    let fields = fields(sequence);
    ProgressionIdentity { begin: fields.begin, end: fields.end, step: fields.step, exclusive: fields.exclusive }
}

/// # Safety
///
/// The receiver must be a live ArithmeticSequence. The argument and
/// environment must stay live across Ruby calls, and the outcomes writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_arithmetic_sequence_equal(
    env: *mut c_void, receiver: Value, other: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if receiver.to_bits() == other.to_bits() {
            return Ok(Value::from_bool(true));
        }
        if unsafe { nat_rust_value_type(other) } != ARITHMETIC_SEQUENCE {
            return Ok(Value::from_bool(false));
        }
        let left = unsafe { progression_identity(receiver) };
        let right = unsafe { progression_identity(other) };
        let equal = |a, b| elements_equal(env, native_exception, a, b, Comparison::Equal);
        Ok(Value::from_bool(equal(left.begin, right.begin)? && equal(left.end, right.end)?
            && equal(left.step, right.step)? && left.exclusive == right.exclusive))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The receiver must be a live ArithmeticSequence. The environment must
/// stay live across Ruby calls, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_arithmetic_sequence_hash(
    env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let identity = unsafe { progression_identity(receiver) };
        let mut digest = ORDERED_HASH_SEED;
        for &field in &[identity.begin, identity.end, identity.step, Value::from_bool(identity.exclusive)] {
            let hash = value_hash(env, field, native_exception)?;
            if !hash.is_nil() {
                digest = append_hash(digest, hash_as_i64(env, hash, native_exception)?);
            }
        }
        box_hash(digest, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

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
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    #[link_name = "floor"]
    fn floor_double(value: f64) -> f64;
}

// Keep these discriminants in sync with arithmetic_sequence_object.cpp.
#[repr(u8)]
enum ProgressionLastError {
    Endless,
    NegativeCount,
    CountTooLarge,
}

fn progression_operation(
    env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_operation(env, receiver, argument, operation, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

// Whether the sequence ascends (`direction`) or how many steps it takes,
// computed once and cached.
fn cached_progression(
    env: *mut c_void, sequence: *mut c_void, direction: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let sequence = Value::from_bits(sequence as u64);
    let data = sequence_data(sequence);
    if direction {
        if unsafe { (*data).ascending } == ASCENDING_UNKNOWN {
            let step = fields(sequence).step;
            let ascending = progression_operation(env, step, Value::from_fixnum(0), ProgressionOperation::Greater, native_exception)?.is_truthy();
            unsafe { (*data).ascending = if ascending { ASCENDING } else { DESCENDING } };
        }
        return Ok(Value::from_bool(unsafe { (*data).ascending } == ASCENDING));
    }
    if unsafe { (*data).step_count }.to_bits() == 0 {
        let fields = fields(sequence);
        let count = calculate_count(env, sequence.to_bits() as *mut c_void, fields.begin, fields.end, fields.step, fields.exclusive, native_exception)?;
        unsafe { (*data).step_count = count };
    }
    Ok(unsafe { (*data).step_count })
}

fn progression_box(env: *mut c_void, value: f64, integer: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_box(env, value, integer, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

pub(crate) fn finite_float_count(begin: f64, end: f64, step: f64, exclusive: bool) -> f64 {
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
        let begin = numeric_double(env, begin, native_exception)?;
        let end = numeric_double(env, end, native_exception)?;
        let step = numeric_double(env, step, native_exception)?;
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

fn converted_progression(
    env: *mut c_void, mut progression: ArithmeticProgression, bounded: bool, native_exception: *mut c_void,
) -> RubyResult<ArithmeticProgression> {
    let float = |value| progression_operation(env, value, Value::NIL, ProgressionOperation::Float, native_exception);
    let is_float = |value| unsafe { nat_rust_value_type(value) } == FLOAT;
    if is_float(progression.step) || is_float(progression.begin) || is_float(progression.end) {
        progression.step = float(progression.step)?;
        progression.begin = float(progression.begin)?;
        if bounded {
            progression.end = float(progression.end)?;
        }
    }
    Ok(progression)
}

fn progression_value_at(
    env: *mut c_void, progression: &ArithmeticProgression, index: Value, bounded: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    use ProgressionOperation::{Add, Greater, Less, Multiply};
    let op = |receiver, argument, operation| progression_operation(env, receiver, argument, operation, native_exception);
    let offset = op(progression.step, index, Multiply)?;
    let value = op(offset, progression.begin, Add)?;
    let comparison = if progression.ascending { Greater } else { Less };
    if bounded && op(value, progression.end, comparison)?.is_truthy() {
        Ok(progression.end)
    } else {
        Ok(value)
    }
}

fn progression_last_error(
    env: *mut c_void, error: ProgressionLastError, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_progression_last_error(env, error, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn progression_last(
    env: *mut c_void, sequence: *mut c_void, begin: Value, end: Value, step: Value, exclusive: bool, requested: Option<Value>,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    use ProgressionOperation::{Add, Greater, Infinite, IntegerDifference, Less, Multiply, Subtract, ToInteger};
    if end.is_nil() {
        return progression_last_error(env, ProgressionLastError::Endless, native_exception);
    }
    let op = |receiver, argument, operation| progression_operation(env, receiver, argument, operation, native_exception);
    if op(begin, Value::NIL, Infinite)?.is_truthy() || op(end, Value::NIL, Infinite)?.is_truthy() {
        let first = numeric_double(env, begin, native_exception)?;
        let last = numeric_double(env, end, native_exception)?;
        let stride = numeric_double(env, step, native_exception)?;
        return progression_box(env, (last - first) / stride, true, native_exception);
    }

    let count = cached_progression(env, sequence, false, native_exception)?;
    let ascending = cached_progression(env, sequence, true, native_exception)?.is_truthy();
    if count.as_fixnum() == Some(0) && requested.is_none() {
        return Ok(Value::NIL);
    }
    let comparison = if ascending { Greater } else { Less };
    if count.as_fixnum() == Some(0) && op(begin, end, comparison)?.is_truthy() {
        return ArrayHandle::create(0, native_exception).map(|(_, value)| value);
    }
    let limit = if let Some(requested) = requested {
        let length = op(requested, Value::NIL, ToInteger)?;
        if integer_order(length, Value::from_fixnum(0), native_exception)? == Ordering::Less {
            return progression_last_error(env, ProgressionLastError::NegativeCount, native_exception);
        }
        Some(if integer_order(length, count, native_exception)? == Ordering::Greater { count } else { length })
    } else {
        None
    };
    let progression = converted_progression(env, ArithmeticProgression { begin, end, step, count, ascending }, true, native_exception)?;
    let infinite_stride = op(progression.step, Value::NIL, Infinite)?.is_truthy();
    let floating_stride = unsafe { nat_rust_value_type(progression.step) } == FLOAT;
    let value_at = |index| {
        if infinite_stride {
            Ok(progression.begin)
        } else {
            progression_value_at(env, &progression, index, true, native_exception)
        }
    };

    let last_value = || -> RubyResult<Value> {
        let index = op(count, Value::from_fixnum(1), IntegerDifference)?;
        if exclusive && floating_stride && !infinite_stride {
            // When an exclusive endpoint is exactly the next value, anchor
            // the tail there to avoid rounding every returned value upward.
            let offset = op(progression.step, count, Multiply)?;
            let next = op(offset, progression.begin, Add)?;
            if compare_elements(env, native_exception, next, progression.end, Comparison::Equal)?.is_truthy() {
                return op(progression.end, progression.step, Subtract);
            }
        }
        value_at(index)
    };
    let Some(tail_count) = limit else { return last_value() };
    let Some(length) = tail_count.as_fixnum() else {
        return progression_last_error(env, ProgressionLastError::CountTooLarge, native_exception);
    };
    let length = length as usize;
    if length > MAX_CAPACITY {
        return progression_last_error(env, ProgressionLastError::CountTooLarge, native_exception);
    }
    let (_, array) = ArrayHandle::create(length, native_exception)?;
    let float_tail = if length != 0 && floating_stride && !infinite_stride { Some(last_value()?) } else { None };
    let mut index = op(count, tail_count, IntegerDifference)?;
    let includes_start = index.as_fixnum() == Some(0);
    let mut remaining = length;
    while remaining != 0 {
        let value = if let Some(last) = float_tail {
            if remaining == 1 {
                last
            } else if includes_start && remaining == length {
                progression.begin
            } else {
                let distance = Value::from_nonnegative_fixnum(remaining.wrapping_sub(1));
                let offset = op(progression.step, distance, Multiply)?;
                op(last, offset, Subtract)?
            }
        } else {
            value_at(index)?
        };
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(array, value, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        remaining = remaining.wrapping_sub(1);
        if remaining != 0 && float_tail.is_none() {
            index = next_integer(index, native_exception)?;
        }
    }
    Ok(array)
}

/// # Safety
///
/// The environment, sequence, and arguments must stay live across Ruby
/// calls. The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_arithmetic_sequence_last(
    env: *mut c_void, sequence: *mut c_void, begin: Value, end: Value, step: Value, exclusive: bool, requested: Value, has_count: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = progression_last(env, sequence, begin, end, step, exclusive, has_count.then_some(requested), native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

fn iterate(
    env: *mut c_void, progression: ArithmeticProgression, native_exception: *mut c_void,
    mut visit: impl FnMut(Value) -> RubyResult<()>,
) -> RubyResult<()> {
    use ProgressionOperation::{Greater, Infinite, Less};
    let operation = |receiver, argument, op| progression_operation(env, receiver, argument, op, native_exception);
    let comparison = if progression.ascending { Greater } else { Less };
    let beyond = |value, bound| operation(value, bound, comparison).map(Value::is_truthy);
    let infinite = |value| operation(value, Value::NIL, Infinite).map(Value::is_truthy);
    let zero = Value::from_fixnum(0);
    let end = progression.end;
    let mut unbounded = end.is_nil() || (infinite(end)? && beyond(end, zero)?);
    let progression = converted_progression(env, progression, !unbounded, native_exception)?;
    let ArithmeticProgression { begin, end, step, count, .. } = progression;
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
        visit(progression_value_at(env, &progression, index, !unbounded, native_exception)?)?;
        index = next_integer(index, native_exception)?;
    }
    Ok(())
}

// Yields each element to `block`, or to `yielder` when there's no block.
fn iterate_sequence(env: *mut c_void, sequence: Value, block: *mut c_void, yielder: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let pointer = sequence.to_bits() as *mut c_void;
    let count = cached_progression(env, pointer, false, native_exception)?;
    let ascending = cached_progression(env, pointer, true, native_exception)?.is_truthy();
    let fields = fields(sequence);
    let progression = ArithmeticProgression { begin: fields.begin, end: fields.end, step: fields.step, count, ascending };
    if block.is_null() {
        iterate(env, progression, native_exception, |item| {
            progression_operation(env, yielder, item, ProgressionOperation::Yield, native_exception).map(|_| ())
        })
    } else {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        iterate(env, progression, native_exception, |item| block.run(&[item]).map(|_| ()))
    }?;
    Ok(sequence)
}

/// Feeds every element to an Enumerator::Yielder, for the block that
/// arithmetic_sequence_object.cpp passes to Enumerator#initialize.
///
/// # Safety
///
/// The environment, sequence, and yielder must stay live across Ruby calls,
/// and the outcome slots must be writable.
#[no_mangle]
// The Enumerator block of a sequence: feeds the yielder every element.
unsafe extern "C" fn yield_all(
    env: *mut c_void, sequence: Value, args: *mut c_void, _block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let yielder = if unsafe { (*args.cast::<crate::args::NativeArgs>()).cursor.size(true) } > 0 {
        unsafe { crate::args::shift_native_argument(args) }
    } else {
        Value::NIL
    };
    unsafe { write_value_outcome(iterate_sequence(env, sequence, core::ptr::null_mut(), yielder, native_exception), payload) }
}

// An Enumerator::ArithmeticSequence is an object header followed by this
// data. Rust lays the object out itself; there's no C++ class.
#[repr(C)]
struct SequenceData {
    begin: Value,
    end: Value,
    raw_step: Value,
    // The Range method that made it, as a String, or nil for Numeric#step.
    range_method: Value,
    // Zero until the count is computed.
    step_count: Value,
    exclusive: bool,
    ascending: u8,
}

const ASCENDING_UNKNOWN: u8 = 0;
const ASCENDING: u8 = 1;
const DESCENDING: u8 = 2;
const SEQUENCE_DATA_OFFSET: usize = 48;
const SEQUENCE_SIZE: usize = SEQUENCE_DATA_OFFSET + core::mem::size_of::<SequenceData>();

fn sequence_data(sequence: Value) -> *mut SequenceData {
    (sequence.to_bits() as *mut u8).wrapping_add(SEQUENCE_DATA_OFFSET).cast()
}

fn allocate_sequence(klass: *mut c_void, data: SequenceData, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, ARITHMETIC_SEQUENCE, SEQUENCE_SIZE, ne)?;
    let sequence = Value::from_bits(cell as u64);
    unsafe { sequence_data(sequence).write(data) };
    Ok(sequence)
}

/// A new sequence, initialized as an Enumerator over its elements.
fn new_sequence(env: *mut c_void, range_method: Value, begin: Value, end: Value, step: Value, exclusive: bool, ne: *mut c_void) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::ArithmeticSequence) };
    let data = SequenceData { begin, end, raw_step: step, range_method, step_count: Value::from_bits(0), exclusive, ascending: ASCENDING_UNKNOWN };
    let sequence = allocate_sequence(klass, data, ne)?;
    // Enumerator#initialize, with a block that yields every element.
    let enumerator = crate::top_level_constant(env, c"Enumerator", ne)?;
    let name = crate::value::intern_method_name(c"initialize", ne)?;
    let Some((initialize, _)) = crate::module_object::find_method(enumerator.to_bits() as *mut c_void, name.to_bits() as *mut c_void) else {
        return crate::errors::raise(env, c"NoMethodError", &[crate::errors::Part::Text(b"Enumerator#initialize is missing")], ne);
    };
    let block = unsafe { crate::block::checked_block(sequence, crate::block::closure_env(&[]), yield_all, 1, false, core::ptr::null()) };
    let mut args = crate::args::NativeArgs::empty();
    sequence_outcome(|p| unsafe {
        crate::method::nat_rust_invoke_bound_method(env, sequence, initialize, core::ptr::addr_of_mut!(args).cast(), block, ne, p)
    })?;
    Ok(sequence)
}

/// A sequence from Range#step or Range#%; `range_method` names the method.
///
/// # Safety
///
/// The environment and values must stay live across Ruby calls, and the
/// outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_arithmetic_sequence(
    env: *mut c_void, range_method: Value, begin: Value, end: Value, step: Value, exclusive: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(new_sequence(env, range_method, begin, end, step, exclusive, native_exception), payload) }
}

/// Enumerator::ArithmeticSequence.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_arithmetic_sequence(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = SequenceData {
        begin: Value::NIL,
        end: Value::NIL,
        raw_step: Value::NIL,
        range_method: Value::NIL,
        step_count: Value::from_bits(0),
        exclusive: false,
        ascending: ASCENDING_UNKNOWN,
    };
    unsafe { write_value_outcome(allocate_sequence(klass.to_bits() as *mut c_void, data, native_exception), payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*sequence_data(Value::from_bits(object as u64)) };
    let values = [data.begin, data.end, data.raw_step, data.range_method, data.step_count];
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        let status = unsafe { crate::nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

#[repr(C)]
pub(crate) struct SequenceFields {
    pub(crate) begin: Value,
    pub(crate) end: Value,
    pub(crate) step: Value,
    raw_step: Value,
    pub(crate) exclusive: bool,
}

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

pub(crate) fn fields(sequence: Value) -> SequenceFields {
    let data = unsafe { &*sequence_data(sequence) };
    let step = if data.raw_step.is_nil() { Value::from_fixnum(1) } else { data.raw_step };
    SequenceFields { begin: data.begin, end: data.end, step, raw_step: data.raw_step, exclusive: data.exclusive }
}

fn sequence_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn sequence_pointer(sequence: Value) -> *mut c_void {
    sequence.to_bits() as *mut c_void
}

crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_begin, |_, s, _, _, _, _| Ok(fields(s).begin));
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_end, |_, s, _, _, _, _| Ok(fields(s).end));
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_step, |_, s, _, _, _, _| Ok(fields(s).step));
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_exclude_end_p, |_, s, _, _, _, _| Ok(Value::from_bool(fields(s).exclusive)));
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_eq, |env, s, args, _, _, ne| {
    sequence_outcome(|p| unsafe { nat_rust_arithmetic_sequence_equal(env, s, args.get(0), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_hash_method, |env, s, _, _, _, ne| {
    sequence_outcome(|p| unsafe { nat_rust_arithmetic_sequence_hash(env, s, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_inspect_method, |env, s, _, _, _, ne| {
    let method = unsafe { (*sequence_data(s)).range_method };
    let raw = fields(s);
    let slot: *mut *const RecursionFrame = unsafe { nat_rust_fiber_recursion_slot() }.cast();
    sequence_outcome(|p| unsafe { nat_rust_arithmetic_sequence_inspect(env, s, raw.begin, raw.end, raw.raw_step, raw.exclusive, method, slot, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_last_method, |env, s, args, _, _, ne| {
    let raw = fields(s);
    let has_count = args.len() > 0;
    let requested = if has_count { args.get(0) } else { Value::NIL };
    sequence_outcome(|p| unsafe { nat_rust_arithmetic_sequence_last(env, sequence_pointer(s), raw.begin, raw.end, raw.step, raw.exclusive, requested, has_count, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_size_method, |env, s, _, _, _, ne| {
    let raw = fields(s);
    sequence_outcome(|p| unsafe { nat_rust_arithmetic_sequence_size(env, sequence_pointer(s), raw.begin, raw.end, raw.step, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_arithmetic_sequence_each, |env, s, _, _, b, ne| {
    if b.is_null() {
        return Ok(s);
    }
    iterate_sequence(env, s, b, Value::NIL, ne)
});

crate::rust_call::rust_call!(nat_rust_arithmetic_sequence_from_numeric, |env, receiver, args, ne| {
    new_sequence(env, Value::NIL, receiver, args.get(0), args.get(1), false, ne)
});

// One step of sequence arithmetic, sent to the operands so user-defined
// numerics work.
unsafe fn nat_rust_progression_operation(
    env: *mut c_void, receiver: Value, argument: Value, operation: ProgressionOperation, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::integer_methods::{integer_arithmetic, IntegerArithmetic};
    use crate::value::{coerce_value, ValueConversion};
    let send = |name: &core::ffi::CStr, arguments: &[Value]| crate::send_with_arguments(env, receiver, name, arguments, native_exception);
    let outcome = match operation {
        ProgressionOperation::Add => send(c"+", &[argument]),
        ProgressionOperation::Multiply => send(c"*", &[argument]),
        ProgressionOperation::Greater => send(c">", &[argument]),
        ProgressionOperation::Less => send(c"<", &[argument]),
        ProgressionOperation::Infinite => send(c"infinite?", &[]),
        ProgressionOperation::Float => coerce_value(env, receiver, ValueConversion::Float, native_exception),
        ProgressionOperation::Yield => send(c"<<", &[argument]),
        ProgressionOperation::Subtract => send(c"-", &[argument]),
        ProgressionOperation::Divide => send(c"/", &[argument]),
        ProgressionOperation::Floor => send(c"floor", &[]),
        ProgressionOperation::ToInteger => coerce_value(env, receiver, ValueConversion::Integer, native_exception),
        ProgressionOperation::IntegerDifference => integer_arithmetic(env, receiver, argument, IntegerArithmetic::Subtract, native_exception),
        ProgressionOperation::IntegerQuotient => integer_arithmetic(env, receiver, argument, IntegerArithmetic::Divide, native_exception),
        ProgressionOperation::IntegerRemainder => integer_arithmetic(env, receiver, argument, IntegerArithmetic::Modulo, native_exception),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// A Float element, or an Integer one for integer sequences.
unsafe fn nat_rust_progression_box(env: *mut c_void, value: f64, integer: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::float_object::box_float(value, native_exception).and_then(|float| {
        if integer { crate::value::coerce_value(env, float, crate::value::ValueConversion::Integer, native_exception) } else { Ok(float) }
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_progression_last_error(env: *mut c_void, error: ProgressionLastError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome: RubyResult<u64> = match error {
        ProgressionLastError::Endless => raise(env, c"RangeError", &[Part::Text(b"cannot get the last element of endless arithmetic sequence")], native_exception),
        ProgressionLastError::NegativeCount => raise(env, c"ArgumentError", &[Part::Text(b"negative array size")], native_exception),
        ProgressionLastError::CountTooLarge => raise(env, c"RangeError", &[Part::Text(b"bignum too big to convert into 'long'")], native_exception),
    };
    unsafe { crate::write_outcome(outcome, payload) }
}
