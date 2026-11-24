use crate::{llvm_runtime::nat_rust_matches_jump, Status};
use core::ffi::c_void;

type BlockCallback =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut u64) -> Status;

extern "C" {
    fn nat_rust_take_block_redo(fiber: *mut c_void) -> bool;
}

// Keep these tags in sync with the LLVM bridge.
#[repr(u32)]
pub(crate) enum BlockJump {
    Propagate = 0,
    Redo = 1,
    Return = 2,
}

/// # Safety
///
/// The exception payload points to a live Ruby exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_block_jump(
    exception: u64,
    redo_point: i64,
    return_point: i64,
) -> BlockJump {
    if redo_point != 0 && unsafe { nat_rust_matches_jump(exception, redo_point) } {
        BlockJump::Redo
    } else if return_point != 0 && unsafe { nat_rust_matches_jump(exception, return_point) } {
        BlockJump::Return
    } else {
        BlockJump::Propagate
    }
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
