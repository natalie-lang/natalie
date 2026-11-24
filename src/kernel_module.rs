use crate::{read_outcome, write_outcome, Block, RubyExit, RubyResult, Status};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_is_stop_iteration(
        env: *mut c_void,
        exception: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_stop_iteration_result(
        env: *mut c_void,
        exception: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

fn run_loop(block: &mut Block) -> RubyResult<u64> {
    loop {
        let exit = match block.run(None) {
            Ok(_) => continue,
            Err(exit) => exit,
        };
        let exception = match exit {
            RubyExit::Exception(exception) => exception,
            _ => return Err(exit),
        };

        let mut payload = 0;
        let status = unsafe {
            nat_rust_is_stop_iteration(block.env, exception, block.native_exception, &mut payload)
        };
        if read_outcome(status, payload)? == 0 {
            return Err(exit);
        }

        let status = unsafe {
            nat_rust_stop_iteration_result(
                block.env,
                exception,
                block.native_exception,
                &mut payload,
            )
        };
        return read_outcome(status, payload);
    }
}

/// # Safety
///
/// The runtime must provide a live environment and block, initialized native
/// exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_loop(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(run_loop(&mut block), payload) }
}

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
