use crate::Status;
use core::ffi::c_void;

type BlockCallback =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut u64) -> Status;

extern "C" {
    fn nat_rust_take_block_redo(fiber: *mut c_void) -> bool;
}

/// # Safety
///
/// The invocation, fiber, and output slots must remain live for the entire
/// call. The callback captures all native exceptions before returning.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_run_block(
    invocation: *mut c_void,
    fiber: *mut c_void,
    call: BlockCallback,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    loop {
        let status = unsafe { call(invocation, native_exception, payload) };
        if !matches!(status, Status::Ok) || !unsafe { nat_rust_take_block_redo(fiber) } {
            return status;
        }
    }
}
