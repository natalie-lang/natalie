use crate::{Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_invoke_bound_method(
        env: *mut c_void,
        receiver: Value,
        method: *const c_void,
        args: *mut c_void,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_invoke_bound_method_missing(
        env: *mut c_void,
        receiver: Value,
        name: *mut c_void,
        args: *mut c_void,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The bound receiver, method, environment, argument frame and any supplied
/// block or missing-method symbol must stay live across dispatch. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_call_bound_method(
    env: *mut c_void,
    receiver: Value,
    method: *const c_void,
    missing_name: *mut c_void,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if missing_name.is_null() {
        unsafe { nat_rust_invoke_bound_method(env, receiver, method, args, block, native_exception, payload) }
    } else {
        unsafe { nat_rust_invoke_bound_method_missing(env, receiver, missing_name, args, block, native_exception, payload) }
    }
}
