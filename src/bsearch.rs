use crate::{
    read_outcome, read_value_outcome, write_outcome, write_value_outcome, Block, RubyResult, Status,
    Value,
};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_bsearch_numeric_sign(
        env: *mut c_void,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_bsearch_box_integer(
        value: i64,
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

// Both sentinels are excluded. i128 keeps the sentinels and their difference
// representable even if a range spans the full native integer domain.
fn search(
    mut low: i128,
    mut high: i128,
    midpoint: impl Fn(i128, i128) -> i128,
    block: &mut Block,
    mut value_at: impl FnMut(i64, &Block) -> RubyResult<Value>,
) -> RubyResult<Option<(i64, Value)>> {
    let mut match_found = None;
    while low.wrapping_add(1) < high {
        let middle = midpoint(low, high);
        let index = middle as i64;
        let candidate = value_at(index, block)?;
        let result = block.run(&[candidate])?;
        match check(block.env, block.native_exception, result)? {
            Decision::Exact => return Ok(Some((index, candidate))),
            Decision::Satisfied => {
                match_found = Some((index, candidate));
                high = middle;
            }
            Decision::Earlier => high = middle,
            Decision::Later => low = middle,
        }
    }
    Ok(match_found)
}

pub(crate) fn array_index(
    len: usize,
    block: &mut Block,
    mut value_at: impl FnMut(usize) -> Value,
) -> RubyResult<Option<usize>> {
    let result = search(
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
    let result = search(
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

/// # Safety
/// The environment and tagged value must be live. Both outcome slots must
/// be valid. The C++ caller uses this to bracket unbounded integer ranges.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_bsearch_check(
    env: *mut c_void,
    native_exception: *mut c_void,
    value: Value,
    payload: *mut u64,
) -> Status {
    let result = check(env, native_exception, value).map(|decision| match decision {
        Decision::Earlier | Decision::Satisfied => 0,
        Decision::Later => 1,
        Decision::Exact => 2,
    });
    unsafe { write_outcome(result, payload) }
}

/// # Safety
/// The environment and block must be live. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_bsearch_integer(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    left: i64,
    right: i64,
    exclude_end: bool,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = range_search(left, right, exclude_end, &mut block, |position, block| {
        let mut payload = 0;
        let status =
            unsafe { nat_rust_bsearch_box_integer(position, block.native_exception, &mut payload) };
        read_value_outcome(status, payload)
    });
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
