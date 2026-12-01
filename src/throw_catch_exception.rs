use crate::{nat_rust_visit_value, read_outcome, RubyExit, RubyResult, Status, Value};
use core::ffi::c_void;

// The native cell supplies aligned inline storage and its GC header.
pub(crate) struct ThrowData {
    tag: Value,
    value: Option<Value>,
}

const _: () = assert!(core::mem::size_of::<ThrowData>() <= 24);
const _: () = assert!(core::mem::align_of::<ThrowData>() <= 8);


/// Initialization receives uninitialized storage. The other entry points
/// receive live payloads and valid output slots where applicable.
///
/// # Safety
///
/// `data` points to writable, uninitialized ThrowData storage, and `value` is
/// null or points to a readable Value.
pub(crate) unsafe fn nat_rust_init_throw_data(
    data: *mut ThrowData,
    tag: Value,
    value: *const Value,
) {
    let value = unsafe { value.as_ref() }.copied();
    unsafe { data.write(ThrowData { tag, value }) };
}

/// # Safety
///
/// `data` holds initialized ThrowData that nothing uses afterward.
pub(crate) unsafe fn nat_rust_drop_throw_data(data: *mut ThrowData) {
    unsafe { data.drop_in_place() };
}

/// # Safety
///
/// `data` points to initialized ThrowData.
pub(crate) unsafe fn nat_rust_throw_data_value(
    data: *const ThrowData,
    result: &mut Value,
) -> bool {
    if let Some(value) = unsafe { (*data).value } {
        *result = value;
        true
    } else {
        false
    }
}

/// # Safety
///
/// `data` points to initialized ThrowData, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_throw_data(
    data: *const ThrowData,
    visitor: *mut c_void) {
    let data = unsafe { &*data };
    unsafe { nat_rust_visit_value(visitor, data.tag) };
    if let Some(value) = data.value {
        return unsafe { nat_rust_visit_value(visitor, value) };
    }
}

pub(crate) fn catch_tags_equal(
    tag: Value,
    candidate: Value,
    ) -> RubyResult<bool> {
    let mut payload = 0;
    let status = nat_rust_catch_tags_equal(tag, candidate, &mut payload);
    Ok(read_outcome(status, payload)? != 0)
}

/// # Safety
///
/// The address must identify a live throw cell. The tag and initialized native
/// exception slot must remain valid during tag comparison.
pub(crate) unsafe fn matching_value(
    jump: u64,
    tag: Value,
    ) -> RubyResult<Option<Value>> {
    let data = unsafe { &*throw_data(jump as *const c_void).cast::<ThrowData>() };
    if catch_tags_equal(data.tag, tag)? {
        Ok(Some(data.value.unwrap_or(Value::NIL)))
    } else {
        Ok(None)
    }
}

pub(crate) fn new_exit(
    tag: Value,
    value: Value,
    ) -> RubyResult<RubyExit> {
    let mut payload = 0;
    let status = nat_rust_new_throw_exit(tag, value, &mut payload);
    read_outcome(status, payload).map(RubyExit::Throw)
}

// object_layout.cpp checks this offset.
fn throw_data(jump: *const c_void) -> *const c_void {
    (jump as *const u8).wrapping_add(8) as *const c_void
}

/// BasicObject#equal? and catch-tag matching: identity, except that equal
/// Integers and equal Floats match.
pub(crate) fn nat_rust_catch_tags_equal(tag: Value, candidate: Value, payload: &mut u64) -> Status {
    let tag_integer = crate::integer_methods::is_integer(tag);
    let candidate_integer = crate::integer_methods::is_integer(candidate);
    let equal = if tag_integer && candidate_integer {
        crate::bignum::compare(tag, candidate) == 0
    } else if tag_integer || candidate_integer {
        false
    } else if let (Some(left), Some(right)) = (crate::float_object::float_operand(tag), crate::float_object::float_operand(candidate)) {
        tag.to_bits() == candidate.to_bits() || left == right
    } else {
        tag.to_bits() == candidate.to_bits()
    };
    *payload = u64::from(equal);
    Status::Ok
}

const THROW_CATCH_KIND: u8 = 11;
const THROW_CATCH_SIZE: usize = 8 + core::mem::size_of::<ThrowData>();

// A ThrowCatchException cell carrying `tag` and `value`.
fn nat_rust_new_throw_exit(tag: Value, value: Value, payload: &mut u64) -> Status {
    let cell = crate::gc::nat_rust_heap_allocate(THROW_CATCH_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(THROW_CATCH_KIND);
        nat_rust_init_throw_data(cell.add(8).cast(), tag, &value);
        *payload = cell as u64;
    }
    Status::Ok
}
