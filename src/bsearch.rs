use crate::{read_outcome, read_value_outcome, write_value_outcome, Block, RubyResult, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_bsearch_numeric_sign(
        env: *mut c_void,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_bsearch_integer_operation(
        env: *mut c_void,
        left: Value,
        right: Value,
        operation: IntegerOperation,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_bsearch_box_float(
        value: f64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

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
        let mut payload = 0;
        let status =
            unsafe { nat_rust_bsearch_numeric_sign(env, value, native_exception, &mut payload) };
        read_outcome(status, payload)? as i64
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
    let mut payload = 0;
    let status = unsafe {
        nat_rust_bsearch_integer_operation(
            block.env,
            left,
            right,
            operation,
            block.native_exception,
            &mut payload,
        )
    };
    read_value_outcome(status, payload)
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

/// # Safety
/// The environment and block must be live, and each bound must be an Integer
/// or nil. At least one bound must be an Integer. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_bsearch_integer(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    left: Value,
    right: Value,
    exclude_end: bool,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = if right.is_nil() {
        bracket_integer_range(&mut block, left, true)
    } else if left.is_nil() {
        bracket_integer_range(&mut block, right, false)
    } else {
        search_integer_bounds(&mut block, left, right, exclude_end, Value::NIL)
    };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
/// The environment and block must be live. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_bsearch_float(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    left: f64,
    right: f64,
    exclude_end: bool,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = range_search(
        float_position(left),
        float_position(right),
        exclude_end,
        &mut block,
        |position, block| {
            let mut payload = 0;
            let status = unsafe {
                nat_rust_bsearch_box_float(float_at(position), block.native_exception, &mut payload)
            };
            read_value_outcome(status, payload)
        },
    );
    unsafe { write_value_outcome(result, payload) }
}
