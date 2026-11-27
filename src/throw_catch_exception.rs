use crate::{nat_rust_visit_value, read_outcome, RubyExit, RubyResult, Status, Value};
use core::ffi::c_void;

// The native cell supplies aligned inline storage and its GC header.
pub(crate) struct ThrowData {
    tag: Value,
    value: Option<Value>,
}

const _: () = assert!(core::mem::size_of::<ThrowData>() <= 24);
const _: () = assert!(core::mem::align_of::<ThrowData>() <= 8);


// Initialization receives uninitialized storage. The other entry points
// receive live payloads and valid output slots where applicable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_throw_data(
    data: *mut ThrowData,
    tag: Value,
    value: *const Value,
) {
    let value = unsafe { value.as_ref() }.copied();
    unsafe { data.write(ThrowData { tag, value }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_throw_data(data: *mut ThrowData) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_throw_data_tag(data: *const ThrowData) -> Value {
    unsafe { (*data).tag }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_throw_data_value(
    data: *const ThrowData,
    result: *mut Value,
) -> bool {
    if let Some(value) = unsafe { (*data).value } {
        unsafe { result.write(value) };
        true
    } else {
        false
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_throw_data(
    data: *const ThrowData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_value(visitor, data.tag, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    if let Some(value) = data.value {
        return unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
    }
    Status::Ok
}

/// # Safety
///
/// The tagged values must be live and the native exception slot initialized.
pub(crate) unsafe fn catch_tags_equal(
    tag: Value,
    candidate: Value,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut payload = 0;
    let status = unsafe { nat_rust_catch_tags_equal(tag, candidate, native_exception, &mut payload) };
    Ok(read_outcome(status, payload)? != 0)
}

/// # Safety
///
/// The address must identify a live throw cell. The tag and initialized native
/// exception slot must remain valid during tag comparison.
pub(crate) unsafe fn matching_value(
    jump: u64,
    tag: Value,
    native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    let data = unsafe { &*throw_data(jump as *const c_void).cast::<ThrowData>() };
    if unsafe { catch_tags_equal(data.tag, tag, native_exception) }? {
        Ok(Some(data.value.unwrap_or(Value::NIL)))
    } else {
        Ok(None)
    }
}

/// # Safety
///
/// The tagged values must remain live across allocation. The native exception
/// slot must be initialized.
pub(crate) unsafe fn new_exit(
    tag: Value,
    value: Value,
    native_exception: *mut c_void,
) -> RubyResult<RubyExit> {
    let mut payload = 0;
    let status = unsafe { nat_rust_new_throw_exit(tag, value, native_exception, &mut payload) };
    read_outcome(status, payload).map(RubyExit::Throw)
}

// object_layout.cpp checks this offset.
unsafe fn throw_data(jump: *const c_void) -> *const c_void {
    (jump as *const u8).wrapping_add(8) as *const c_void
}

/// BasicObject#equal? and catch-tag matching: identity, except that equal
/// Integers and equal Floats match.
///
/// # Safety
///
/// The outcome slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_catch_tags_equal(tag: Value, candidate: Value, _native_exception: *mut c_void, payload: *mut u64) -> Status {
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
    unsafe { payload.write(u64::from(equal)) };
    Status::Ok
}

const THROW_CATCH_KIND: u8 = 11;
const THROW_CATCH_SIZE: usize = 8 + core::mem::size_of::<ThrowData>();

// A ThrowCatchException cell carrying `tag` and `value`.
unsafe fn nat_rust_new_throw_exit(tag: Value, value: Value, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(THROW_CATCH_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe {
        cell.write(THROW_CATCH_KIND);
        nat_rust_init_throw_data(cell.add(8).cast(), tag, &value);
        payload.write(cell as u64);
    }
    Status::Ok
}
