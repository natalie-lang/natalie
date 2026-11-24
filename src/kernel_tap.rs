#![no_std]

use core::ffi::c_void;

// Values from TapStatus in kernel_tap.cpp. Other exit statuses pass through.
const OK: u32 = 0;
const MISSING_BLOCK: u32 = 1;

type Yield = unsafe extern "C" fn(*mut c_void, u64, *mut u64) -> u32;

struct RubyExit {
    status: u32,
    payload: u64,
}

unsafe fn tap(
    context: *mut c_void,
    yield_receiver: Option<Yield>,
    receiver: u64,
) -> Result<u64, RubyExit> {
    let yield_receiver = yield_receiver.ok_or(RubyExit {
        status: MISSING_BLOCK,
        payload: 0,
    })?;
    let mut payload = 0;
    // The adapter owns the context and returns all exceptions as outcomes.
    let status = unsafe { yield_receiver(context, receiver, &mut payload) };
    if status == OK {
        Ok(receiver)
    } else {
        Err(RubyExit { status, payload })
    }
}

/// # Safety
///
/// The callback must accept the context and return normally. The payload must
/// point to writable storage for one word.
#[no_mangle]
pub unsafe extern "C" fn nat_rust_kernel_tap(
    context: *mut c_void,
    yield_receiver: Option<Yield>,
    receiver: u64,
    payload: *mut u64,
) -> u32 {
    let (status, value) = match unsafe { tap(context, yield_receiver, receiver) } {
        Ok(value) => (OK, value),
        Err(exit) => (exit.status, exit.payload),
    };
    unsafe { payload.write(value) };
    status
}
