use crate::{exception_object::matches_jump, method::nat_rust_method_exit_value, Status};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_proc_run_block(
        env: *mut c_void,
        body: *mut c_void,
        args: *mut c_void,
        passed_block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The environment, body, argument frame and any passed block must stay
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_call_proc(
    env: *mut c_void,
    body: *mut c_void,
    args: *mut c_void,
    passed_block: *mut c_void,
    jump_target: i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let status = unsafe {
        nat_rust_proc_run_block(env, body, args, passed_block, native_exception, payload)
    };
    if jump_target != 0 && matches!(status, Status::RubyException) {
        let exception = unsafe { *payload };
        if unsafe { matches_jump(exception, jump_target) } {
            return unsafe { nat_rust_method_exit_value(env, exception, native_exception, payload) };
        }
    }
    status
}
