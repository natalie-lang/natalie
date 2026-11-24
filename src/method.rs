use crate::{llvm_runtime::nat_rust_matches_jump, Status, Value};
use core::ffi::c_void;

// Keep the layout in sync with Rust::CheckedExit in the native bridge.
#[repr(C)]
pub(crate) struct CheckedExit {
    status: Status,
    payload: u64,
}

extern "C" {
    fn nat_rust_is_return_jump(exception: u64) -> bool;
    fn nat_rust_method_exit_value(
        env: *mut c_void,
        exception: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The environment, payload, and native exception slot must be live. A Ruby
/// exit carries a live exception or throw pointer. A non-null checked exit
/// slot must be writable and distinct from the payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_finish_method(
    env: *mut c_void,
    return_point: i64,
    status: Status,
    payload: *mut u64,
    exit: *mut CheckedExit,
    native_exception: *mut c_void,
) -> Status {
    if matches!(status, Status::RubyException) {
        let exception = unsafe { payload.read() };
        // Block-backed methods can accept a return without a specific token.
        let matches_return = if return_point == -1 {
            unsafe { nat_rust_is_return_jump(exception) }
        } else {
            return_point > 0 && unsafe { nat_rust_matches_jump(exception, return_point) }
        };
        if matches_return {
            return unsafe { nat_rust_method_exit_value(env, exception, native_exception, payload) };
        }
    }

    if !exit.is_null() && matches!(status, Status::RubyException | Status::RubyThrow) {
        unsafe {
            exit.write(CheckedExit {
                status,
                payload: payload.read(),
            });
            payload.write(Value::NIL.to_bits());
        }
        return Status::Ok;
    }
    status
}
