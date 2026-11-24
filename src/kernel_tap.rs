use crate::{write_outcome, Block, RubyResult, Status};
use core::ffi::c_void;

fn tap(block: &mut Block, receiver: u64) -> RubyResult<u64> {
    block.run(Some(receiver))?;
    Ok(receiver)
}

/// # Safety
///
/// The runtime must provide a live environment and block, initialized native
/// exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_tap(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    receiver: u64,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(tap(&mut block, receiver), payload) }
}
