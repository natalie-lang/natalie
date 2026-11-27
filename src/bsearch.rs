use crate::{float_object::box_float, Block, RubyResult, Value};
use core::ffi::c_void;


enum Decision {
    Exact,
    Satisfied,
    Earlier,
    Later,
}

#[repr(u8)]
enum IntegerOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
    Compare,
}

fn check(env: *mut c_void, native_exception: *mut c_void, value: Value) -> RubyResult<Decision> {
    if value.is_true() {
        return Ok(Decision::Satisfied);
    }
    if !value.is_truthy() {
        return Ok(Decision::Later);
    }

    let sign = if let Some(integer) = value.as_fixnum() {
        integer
    } else {
        numeric_sign(env, value, native_exception)?
    };
    Ok(match sign {
        0 => Decision::Exact,
        ..0 => Decision::Earlier,
        _ => Decision::Later,
    })
}

fn search<T: Copy>(
    mut low: T,
    mut high: T,
    block: &mut Block,
    mut probe: impl FnMut(T, T, &Block) -> RubyResult<Option<(T, Value)>>,
) -> RubyResult<Option<(T, Value)>> {
    let mut match_found = None;
    while let Some((middle, candidate)) = probe(low, high, block)? {
        let result = block.run(&[candidate])?;
        match check(block.env, block.native_exception, result)? {
            Decision::Exact => return Ok(Some((middle, candidate))),
            Decision::Satisfied => {
                match_found = Some((middle, candidate));
                high = middle;
            }
            Decision::Earlier => high = middle,
            Decision::Later => low = middle,
        }
    }
    Ok(match_found)
}

// Both sentinels are excluded. i128 keeps the sentinels and their difference
// representable even if a range spans the full native integer domain.
fn search_native(
    low: i128,
    high: i128,
    midpoint: impl Fn(i128, i128) -> i128,
    block: &mut Block,
    mut value_at: impl FnMut(i64, &Block) -> RubyResult<Value>,
) -> RubyResult<Option<(i64, Value)>> {
    let result = search(low, high, block, |low, high, block| {
        if low.wrapping_add(1) >= high {
            return Ok(None);
        }
        let middle = midpoint(low, high);
        Ok(Some((middle, value_at(middle as i64, block)?)))
    })?;
    Ok(result.map(|(middle, value)| (middle as i64, value)))
}

pub(crate) fn array_index(
    len: usize,
    block: &mut Block,
    mut value_at: impl FnMut(usize) -> Value,
) -> RubyResult<Option<usize>> {
    let result = search_native(
        -1,
        len as i128,
        |low, high| high.wrapping_sub(high.wrapping_sub(low) >> 1),
        block,
        |index, _| Ok(value_at(index as usize)),
    )?;
    Ok(result.map(|(index, _)| index as usize))
}

fn range_search(
    left: i64,
    right: i64,
    exclude_end: bool,
    block: &mut Block,
    value_at: impl FnMut(i64, &Block) -> RubyResult<Value>,
) -> RubyResult<Value> {
    let result = search_native(
        (left as i128).wrapping_sub(1),
        (right as i128).wrapping_add(i128::from(!exclude_end)),
        |low, high| {
            if (low < 0) == (high < 0) {
                low.wrapping_add(high.wrapping_sub(low) >> 1)
            } else {
                let sum = low.wrapping_add(high);
                // For opposite signs, round toward zero as MRI does.
                sum.wrapping_add(i128::from(sum < 0)) >> 1
            }
        },
        block,
        value_at,
    )?;
    Ok(result.map_or(Value::NIL, |(_, value)| value))
}

// The sign and magnitude of the encoding preserve numeric order. Both
// floating-point zeros map to the same position.
fn float_position(value: f64) -> i64 {
    let bits = (value.to_bits() & (i64::MAX as u64)) as i64;
    if value < 0.0 {
        bits.wrapping_neg()
    } else {
        bits
    }
}

fn float_at(position: i64) -> f64 {
    let bits = position.unsigned_abs();
    f64::from_bits(if position < 0 { bits | (1 << 63) } else { bits })
}

fn integer_operation(
    block: &Block,
    left: Value,
    right: Value,
    operation: IntegerOperation,
) -> RubyResult<Value> {
    let (env, native_exception) = (block.env, block.native_exception);
    let method = match operation {
        IntegerOperation::Add => c"+",
        IntegerOperation::Subtract => c"-",
        IntegerOperation::Multiply => c"*",
        IntegerOperation::Divide => c"div",
        IntegerOperation::Compare => c"<=>",
    };
    let result = crate::send_with_arguments(env, left, method, &[right], native_exception)?;
    if matches!(operation, IntegerOperation::Compare) {
        return Ok(Value::from_fixnum(comparison_sign(env, result, left, right, native_exception)?));
    }
    Ok(result)
}

fn search_integer_bounds(
    block: &mut Block,
    left: Value,
    right: Value,
    exclude_end: bool,
    satisfied: Value,
) -> RubyResult<Value> {
    if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
        let result = range_search(left, right, exclude_end, block, |position, _| {
            Ok(Value::from_fixnum(position))
        })?;
        return Ok(if result.is_nil() { satisfied } else { result });
    }

    let one = Value::from_fixnum(1);
    let two = Value::from_fixnum(2);
    let high = if exclude_end {
        right
    } else {
        integer_operation(block, right, one, IntegerOperation::Add)?
    };
    let low = integer_operation(block, left, one, IntegerOperation::Subtract)?;
    let result = search(low, high, block, |low, high, block| {
        let sum = integer_operation(block, high, low, IntegerOperation::Add)?;
        let middle = integer_operation(block, sum, two, IntegerOperation::Divide)?;
        let comparison = integer_operation(block, low, middle, IntegerOperation::Compare)?;
        Ok((comparison.to_bits() == Value::NEGATIVE_ONE.to_bits()).then_some((middle, middle)))
    })?;
    Ok(result.map_or(Value::NIL, |(_, value)| value))
}

fn bracket_integer_range(block: &mut Block, mut bound: Value, endless: bool) -> RubyResult<Value> {
    let mut step = Value::from_fixnum(if endless { 1 } else { -1 });
    let two = Value::from_fixnum(2);
    let mut satisfied = Value::NIL;
    loop {
        let next = integer_operation(block, bound, step, IntegerOperation::Add)?;
        let result = block.run(&[next])?;
        let decision = check(block.env, block.native_exception, result)?;
        if matches!(decision, Decision::Exact) {
            return Ok(next);
        }
        if matches!(decision, Decision::Satisfied) {
            satisfied = next;
        }
        let move_right = matches!(decision, Decision::Later);
        if endless && !move_right {
            return search_integer_bounds(block, bound, next, false, satisfied);
        }
        if !endless && move_right {
            // MRI includes both limits of the bracket it found, even for
            // a beginless range with an exclusive original endpoint.
            return search_integer_bounds(block, next, bound, false, satisfied);
        }
        step = integer_operation(block, step, two, IntegerOperation::Multiply)?;
        bound = next;
    }
}

pub(crate) fn integer_range(left: Value, right: Value, exclude_end: bool, block: &mut Block) -> RubyResult<Value> {
    if right.is_nil() {
        bracket_integer_range(block, left, true)
    } else if left.is_nil() {
        bracket_integer_range(block, right, false)
    } else {
        search_integer_bounds(block, left, right, exclude_end, Value::NIL)
    }
}

pub(crate) fn float_range(left: f64, right: f64, exclude_end: bool, block: &mut Block) -> RubyResult<Value> {
    range_search(float_position(left), float_position(right), exclude_end, block, |position, block| {
        box_float(float_at(position), block.native_exception)
    })
}

// The sign of a <=> result: nil raises, Integers give their sign, and other
// values are compared with 0.
pub(crate) fn comparison_sign(env: *mut c_void, comparison: Value, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    use crate::errors::Part;
    if comparison.is_nil() {
        let description = if right.as_fixnum().is_some() { Part::Display(right) } else { Part::ClassOf(right) };
        return crate::errors::raise(
            env, c"ArgumentError", &[Part::Text(b"comparison of "), Part::ClassOf(left), Part::Text(b" with "), description, Part::Text(b" failed")],
            native_exception,
        );
    }
    if crate::integer_methods::is_integer(comparison) {
        return Ok(crate::bignum::compare(comparison, Value::from_fixnum(0)) as i64);
    }
    let zero = Value::from_fixnum(0);
    if crate::send_with_arguments(env, comparison, c">", &[zero], native_exception)?.is_truthy() {
        return Ok(1);
    }
    if crate::send_with_arguments(env, comparison, c"<", &[zero], native_exception)?.is_truthy() {
        return Ok(-1);
    }
    Ok(0)
}

// The sign of a numeric bsearch block result.
fn numeric_sign(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    use crate::errors::Part;
    let numeric = crate::top_level_constant(env, c"Numeric", native_exception)?;
    if !unsafe { crate::object::nat_rust_value_is_a(value, numeric) } {
        return crate::errors::raise(
            env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(value), Part::Text(b" (must be numeric, true, false or nil)")],
            native_exception,
        );
    }
    let zero = Value::from_fixnum(0);
    let comparison = crate::send_with_arguments(env, value, c"<=>", &[zero], native_exception)?;
    comparison_sign(env, comparison, value, zero, native_exception)
}
