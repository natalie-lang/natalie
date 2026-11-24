use crate::{
    array_object::ArrayHandle, array_storage::{range_width, resolve_index},
    read_outcome, string_object::{coerce_string_index, copy_string_span, range_endpoints},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_match_capture_count(matched: *const c_void) -> usize;
    fn nat_rust_match_subject(matched: *const c_void) -> *mut c_void;
    fn nat_rust_match_capture_span(matched: *const c_void, index: usize, end: *mut isize) -> isize;
    fn nat_rust_lookup_capture_name(
        env: *mut c_void, matched: *const c_void, name: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_match_capture_index_error(
        env: *mut c_void, index: i64, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_collect_array_element(
        array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn capture(matched: *const c_void, index: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
    if begin < 0 {
        return Ok(Value::NIL);
    }
    let subject = unsafe { nat_rust_match_subject(matched) };
    let length = end.max(begin).wrapping_sub(begin) as usize;
    copy_string_span(subject, begin as usize, length, native_exception)
}

fn single_capture(
    matched: *const c_void, length: usize, index: i64, native_exception: *mut c_void,
) -> RubyResult<Value> {
    // Negative single subscripts select captures only. A slice may include
    // the entire match through the same negative starting position.
    if index < 0 && index.unsigned_abs() == length as u64 {
        return Ok(Value::NIL);
    }
    match resolve_index(length, index) {
        Some(index) => capture(matched, index, native_exception),
        None => Ok(Value::NIL),
    }
}

fn capture_array(
    matched: *const c_void, start: usize, count: usize, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(count, native_exception)?;
    let end = start.wrapping_add(count);
    let mut index = start;
    while index < end {
        let value = capture(matched, index, native_exception)?;
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(array, value, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

fn slice_start(length: usize, index: i64) -> Option<usize> {
    if index == length as i64 { Some(length) } else { resolve_index(length, index) }
}

/// # Safety
///
/// The caller keeps MatchData live and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture(
    matched: *const c_void, index: i64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let length = unsafe { nat_rust_match_capture_count(matched) };
    let result = single_capture(matched, length, index, native_exception);
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The caller keeps MatchData live and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture_array(
    matched: *const c_void, start: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let count = unsafe { nat_rust_match_capture_count(matched) }.saturating_sub(start);
    unsafe { write_value_outcome(capture_array(matched, start, count, native_exception), payload) }
}

/// # Safety
///
/// MatchData, the environment and arguments must remain live across coercion
/// and allocation. The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture_ref(
    env: *mut c_void, matched: *const c_void, index: Value, count: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let length = unsafe { nat_rust_match_capture_count(matched) };
        if !count.is_nil() {
            let index = coerce_string_index(env, index, native_exception)?;
            let count = coerce_string_index(env, count, native_exception)?;
            let Some(start) = slice_start(length, index).filter(|_| count >= 0) else { return Ok(Value::NIL) };
            return capture_array(matched, start, (count as usize).min(length.wrapping_sub(start)), native_exception);
        }

        let mut detail = 0;
        let status = unsafe { nat_rust_lookup_capture_name(env, matched, index, native_exception, &mut detail) };
        let named = read_outcome(status, detail)?;
        if named != u64::MAX {
            return capture(matched, named as usize, native_exception);
        }
        if let Some((begin, end, exclude_end)) = range_endpoints(index) {
            let first = if begin.is_nil() { 0 } else { coerce_string_index(env, begin, native_exception)? };
            let last = if end.is_nil() { -1 } else { coerce_string_index(env, end, native_exception)? };
            let Some(start) = slice_start(length, first) else { return Ok(Value::NIL) };
            let width = range_width(length, start as i64, last, end.is_nil() || !exclude_end) as usize;
            return capture_array(matched, start, width.min(length.wrapping_sub(start)), native_exception);
        }

        let index = coerce_string_index(env, index, native_exception)?;
        if i32::try_from(index).is_err() {
            let status = unsafe { nat_rust_match_capture_index_error(env, index, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        single_capture(matched, length, index, native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}
