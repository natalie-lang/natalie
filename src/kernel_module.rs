use crate::{
    env::{catch_tags_equal, has_catch},
    read_outcome, read_value_outcome, write_value_outcome, Block, RubyExit, RubyResult, Status, Value,
};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_new_throw_exit(
        tag: Value,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_raise_uncaught_throw(
        env: *mut c_void,
        tag: Value,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_throw_tag(jump: *const c_void) -> Value;
    fn nat_rust_throw_value(jump: *const c_void) -> Value;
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

fn run_catch(block: &mut Block, tag: Value) -> RubyResult<Value> {
    let result = block.run(&[tag]);
    let Err(RubyExit::Throw(jump)) = result else {
        return result;
    };
    let cell = jump as *const c_void;
    let target = unsafe { nat_rust_throw_tag(cell) };
    if unsafe { catch_tags_equal(target, tag, block.native_exception) }? {
        Ok(unsafe { nat_rust_throw_value(cell) })
    } else {
        Err(RubyExit::Throw(jump))
    }
}

/// # Safety
///
/// The catch frame, block and tag must remain live across Ruby calls. The
/// exception slot must be initialized and the result slot writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_catch(
    env: *mut c_void,
    block: *mut c_void,
    tag: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_value_outcome(run_catch(&mut block, tag), payload) }
}

unsafe fn throw(
    env: *mut c_void,
    tag: Value,
    value: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut payload = 0;
    if unsafe { has_catch(env, tag, native_exception) }? {
        let status = unsafe { nat_rust_new_throw_exit(tag, value, native_exception, &mut payload) };
        Err(RubyExit::Throw(read_outcome(status, payload)?))
    } else {
        let status =
            unsafe { nat_rust_raise_uncaught_throw(env, tag, value, native_exception, &mut payload) };
        read_value_outcome(status, payload)
    }
}

/// # Safety
///
/// The caller supplies a live environment and tagged values, initialized
/// native exception storage, and a writable outcome slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_throw(
    env: *mut c_void,
    tag: Value,
    value: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe { throw(env, tag, value, native_exception) };
    unsafe { write_value_outcome(result, payload) }
}

fn run_loop(block: &mut Block) -> RubyResult<Value> {
    loop {
        let exit = match block.run(&[]) {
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
        return read_value_outcome(status, payload);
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
    unsafe { write_value_outcome(run_loop(&mut block), payload) }
}

fn tap(block: &mut Block, receiver: Value) -> RubyResult<Value> {
    block.run(&[receiver])?;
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
    receiver: Value,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_value_outcome(tap(&mut block, receiver), payload) }
}
