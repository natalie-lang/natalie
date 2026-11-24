use crate::{
    env::{current_exception, has_catch},
    read_outcome, read_value_outcome, throw_catch_exception, write_value_outcome, Block, RubyExit,
    RubyResult, Status, Value,
};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_take_send_name(
        env: *mut c_void,
        args: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_forward_send(
        env: *mut c_void,
        receiver: Value,
        name: *mut c_void,
        args: *mut c_void,
        block: *mut c_void,
        public_only: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_create_exception_for_raise(
        env: *mut c_void,
        args: *mut c_void,
        current: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_env_prepare_raised_exception(
        env: *mut c_void,
        exception: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_create_uncaught_throw(
        env: *mut c_void,
        tag: Value,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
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
    fn nat_rust_loop_enumerator(
        env: *mut c_void,
        receiver: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_tap_missing_block(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The environment, receiver, argument frame and any block must stay
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_dynamic_send(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    public_only: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let status = unsafe { nat_rust_take_send_name(env, args, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let name = unsafe { *payload } as *mut c_void;
    unsafe {
        nat_rust_forward_send(
            env, receiver, name, args, block, public_only, native_exception, payload,
        )
    }
}

unsafe fn raise_prepared(
    env: *mut c_void,
    exception: u64,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe {
        nat_rust_env_prepare_raised_exception(
            env,
            exception as *mut c_void,
            native_exception,
            &mut result,
        )
    };
    read_outcome(status, result)?;
    Err(RubyExit::Exception(exception))
}

/// # Safety
///
/// The environment and argument frame must remain live across callbacks.
/// The native exception and result slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_raise(
    env: *mut c_void,
    args: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let current = unsafe { current_exception(env) };
    let mut result = 0;
    let outcome = (|| {
        let status = unsafe {
            nat_rust_create_exception_for_raise(env, args, current, native_exception, &mut result)
        };
        let exception = read_outcome(status, result)?;
        unsafe { raise_prepared(env, exception, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn run_catch(block: &mut Block, tag: Value) -> RubyResult<Value> {
    let result = block.run(&[tag]);
    let Err(RubyExit::Throw(jump)) = result else {
        return result;
    };
    unsafe { throw_catch_exception::matching_value(jump, tag, block.native_exception) }?
        .ok_or(RubyExit::Throw(jump))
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
    if unsafe { has_catch(env, tag, native_exception) }? {
        Err(unsafe { throw_catch_exception::new_exit(tag, value, native_exception) }?)
    } else {
        let mut payload = 0;
        let status =
            unsafe { nat_rust_create_uncaught_throw(env, tag, value, native_exception, &mut payload) };
        let exception = read_outcome(status, payload)?;
        unsafe { raise_prepared(env, exception, native_exception) }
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
/// The runtime must provide a live environment and receiver, a live block
/// when present, and valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_loop(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if block.is_null() {
        return unsafe { nat_rust_loop_enumerator(env, receiver, native_exception, payload) };
    }
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_value_outcome(run_loop(&mut block), payload) }
}

fn tap(block: &mut Block, receiver: Value) -> RubyResult<Value> {
    block.run(&[receiver])?;
    Ok(receiver)
}

/// # Safety
///
/// The runtime must provide a live environment and receiver, a live block
/// when present, and valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_tap(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if block.is_null() {
        return unsafe { nat_rust_tap_missing_block(env, native_exception, payload) };
    }
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_value_outcome(tap(&mut block, receiver), payload) }
}
