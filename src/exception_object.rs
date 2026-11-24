use crate::{
    array_object::ArrayHandle, env::current_exception, nat_rust_visit_cell, nat_rust_visit_value,
    Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

const RETURN_JUMP: c_int = 1;
const NO_JUMP: c_int = 2;

// Native methods access these fields until exception methods move to Rust.
#[repr(C)]
pub(crate) struct ExceptionData {
    message: Value,
    backtrace: *mut c_void,
    backtrace_value: *mut c_void,
    backtrace_locations: *mut c_void,
    cause: *mut c_void,
    break_point: i64,
    jump_type: c_int,
}

const _: () = assert!(core::mem::size_of::<ExceptionData>() == 56);
const _: () = assert!(core::mem::align_of::<ExceptionData>() == 8);
const _: () = assert!(core::mem::offset_of!(ExceptionData, break_point) == 40);
const _: () = assert!(core::mem::offset_of!(ExceptionData, jump_type) == 48);

extern "C" {
    fn nat_rust_exception_data(exception: *const c_void) -> *const ExceptionData;
    fn nat_rust_env_capture_backtrace(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_exception_render_backtrace(
        backtrace: *mut c_void,
        locations: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_exception_wrap_backtrace_string(
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_exception_invalid_backtrace(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_value_is_string(value: Value) -> bool;
}

impl ExceptionData {
    fn new(message: Value) -> Self {
        Self {
            message,
            backtrace: null_mut(),
            backtrace_value: null_mut(),
            backtrace_locations: null_mut(),
            cause: null_mut(),
            break_point: 0,
            jump_type: NO_JUMP,
        }
    }

    fn matches_jump(&self, target: i64) -> bool {
        self.jump_type != NO_JUMP && self.break_point != 0 && self.break_point == target
    }
}

/// # Safety
///
/// The destination must be writable native exception payload storage.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_exception_data(
    destination: *mut ExceptionData,
    message: Value,
) {
    unsafe { destination.write(ExceptionData::new(message)) };
}

/// # Safety
///
/// The source must be live and the destination writable storage for the copy.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_exception_data(
    destination: *mut ExceptionData,
    source: *const ExceptionData,
) {
    let source = unsafe { &*source };
    // An exception copy retains its Ruby state and starts with no jump target.
    unsafe {
        destination.write(ExceptionData {
            backtrace: source.backtrace,
            backtrace_value: source.backtrace_value,
            backtrace_locations: source.backtrace_locations,
            cause: source.cause,
            ..ExceptionData::new(source.message)
        })
    };
}

/// # Safety
///
/// The payload must belong to a live exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_matches_jump(
    data: *const ExceptionData,
    target: i64,
) -> bool {
    unsafe { (*data).matches_jump(target) }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn matches_jump(payload: u64, target: i64) -> bool {
    let data = unsafe { nat_rust_exception_data(payload as *const c_void) };
    unsafe { (*data).matches_jump(target) }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn is_return_jump(payload: u64) -> bool {
    let data = unsafe { nat_rust_exception_data(payload as *const c_void) };
    unsafe { (*data).jump_type == RETURN_JUMP }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn is_local_jump(payload: u64) -> bool {
    let data = unsafe { nat_rust_exception_data(payload as *const c_void) };
    unsafe { (*data).jump_type != NO_JUMP }
}

/// # Safety
///
/// The native caller keeps the frame and writable exception live across
/// backtrace capture and supplies valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_prepare_exception(
    env: *mut c_void,
    exception: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { nat_rust_exception_data(exception) }.cast_mut();
    // A re-raise keeps the backtrace already captured for this exception.
    if unsafe { (*data).backtrace.is_null() } {
        let status = unsafe { nat_rust_env_capture_backtrace(env, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { (*data).backtrace = *payload as *mut c_void };
    }
    if unsafe { (*data).cause.is_null() } {
        let cause = unsafe { current_exception(env) };
        if !cause.is_null() && cause != exception {
            unsafe { (*data).cause = cause };
        }
    }
    Status::Ok
}

/// # Safety
///
/// The receiver must stay live and writable across allocation. The outcome
/// slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_backtrace(
    exception: *mut c_void,
    locations: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { nat_rust_exception_data(exception) }.cast_mut();
    let cache = if locations {
        unsafe { &raw mut (*data).backtrace_locations }
    } else {
        unsafe { &raw mut (*data).backtrace_value }
    };
    let cached = unsafe { *cache };
    if !cached.is_null() {
        unsafe { *payload = cached as u64 };
        return Status::Ok;
    }
    let backtrace = unsafe { (*data).backtrace };
    if backtrace.is_null() {
        unsafe { *payload = Value::NIL.to_bits() };
        return Status::Ok;
    }

    let status = unsafe {
        nat_rust_exception_render_backtrace(backtrace, locations, native_exception, payload)
    };
    if matches!(status, Status::Ok) {
        unsafe { *cache = *payload as *mut c_void };
    }
    status
}

/// # Safety
///
/// The environment, receiver, and value must stay live across allocation.
/// The receiver must be writable and the outcome slots valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_set_backtrace(
    env: *mut c_void,
    exception: *mut c_void,
    value: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { nat_rust_exception_data(exception) }.cast_mut();
    if value.is_nil() {
        unsafe {
            (*data).backtrace_value = null_mut();
            *payload = value.to_bits();
        }
        return Status::Ok;
    }

    let replacement = if let Some(array) = ArrayHandle::from_value(value) {
        let mut index = 0;
        while let Some(element) = array.get(index) {
            if !unsafe { nat_rust_value_is_string(element) } {
                return unsafe { nat_rust_exception_invalid_backtrace(env, native_exception, payload) };
            }
            index = index.wrapping_add(1);
        }
        value.to_bits()
    } else if unsafe { nat_rust_value_is_string(value) } {
        let status = unsafe {
            nat_rust_exception_wrap_backtrace_string(value, native_exception, payload)
        };
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { *payload }
    } else {
        return unsafe { nat_rust_exception_invalid_backtrace(env, native_exception, payload) };
    };
    unsafe {
        (*data).backtrace_value = replacement as *mut c_void;
        *payload = replacement;
    }
    Status::Ok
}

/// # Safety
///
/// The payload and visitor must be live and the outcome slots valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_exception_data(
    data: *const ExceptionData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_value(visitor, data.message, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let mut children: &[*mut c_void] =
        &[data.backtrace, data.backtrace_value, data.backtrace_locations, data.cause];
    while let Some((&child, rest)) = children.split_first() {
        let status = unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        children = rest;
    }
    Status::Ok
}
