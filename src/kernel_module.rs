use crate::{
    args::Args,
    env::{current_exception, has_catch, raise_prepared},
    module_object::{define_copied_method, define_method_name, nat_rust_read_method_body, MethodBodyKind},
    object::singleton_class,
    read_outcome, read_value_outcome, throw_catch_exception, write_value_outcome, Block, RubyExit,
    RubyResult, Status, Value,
};
use core::{ffi::c_void, ptr};

extern "C" {
    fn nat_rust_singleton_method_body_error(
        env: *mut c_void,
        source: Value,
        supplied: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_install_singleton_method(
        env: *mut c_void,
        receiver: Value,
        name: Value,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_probe_respond_to(
        env: *mut c_void,
        receiver: Value,
        name: Value,
        lookup_class: *mut *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_respond_to_missing(
        env: *mut c_void,
        receiver: Value,
        lookup_class: *mut c_void,
        name: Value,
        include_all: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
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
        start: usize,
        count: usize,
        has_keywords: bool,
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
/// The environment, receiver, name, and any supplied source or block must
/// remain live across callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_singleton_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    source: Value,
    has_source: bool,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let (body, copied) = if has_source {
            let mut body = ptr::null_mut();
            match unsafe { nat_rust_read_method_body(source, &mut body) } {
                MethodBodyKind::Proc => (body, false),
                MethodBodyKind::Method => (body, true),
                MethodBodyKind::Invalid => {
                    let status = unsafe {
                        nat_rust_singleton_method_body_error(
                            env, source, true, native_exception, &mut result,
                        )
                    };
                    return read_value_outcome(status, result);
                }
            }
        } else if block.is_null() {
            let status = unsafe {
                nat_rust_singleton_method_body_error(
                    env, source, false, native_exception, &mut result,
                )
            };
            return read_value_outcome(status, result);
        } else {
            (block, false)
        };

        let name = unsafe { define_method_name(env, name, native_exception) }?;
        if copied {
            let singleton = unsafe { singleton_class(env, receiver, native_exception) }?;
            return unsafe {
                define_copied_method(
                    env, singleton, name.to_bits() as *mut c_void, body, native_exception,
                )
            };
        }
        let status = unsafe {
            nat_rust_install_singleton_method(
                env, receiver, name, body, native_exception, &mut result,
            )
        };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, receiver and name must stay live across callbacks.
/// The native exception slot must be valid.
pub(crate) unsafe fn respond_to_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    include_all: bool,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    const NON_PUBLIC: u64 = 1;
    const PUBLIC: u64 = 2;

    let mut klass = core::ptr::null_mut();
    let mut payload = 0;
    let status = unsafe {
        nat_rust_probe_respond_to(env, receiver, name, &mut klass, native_exception, &mut payload)
    };
    let presence = read_outcome(status, payload)?;
    if presence == PUBLIC || (include_all && presence == NON_PUBLIC) {
        return Ok(true);
    }
    let status = unsafe {
        nat_rust_respond_to_missing(
            env, receiver, klass, name, include_all, native_exception, &mut payload,
        )
    };
    Ok(read_value_outcome(status, payload)?.is_truthy())
}

/// # Safety
///
/// The environment, receiver and name must stay live across callbacks.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_respond_to(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    include_all: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe { respond_to_method(env, receiver, name, include_all, native_exception) };
    unsafe { write_value_outcome(result.map(Value::from_bool), payload) }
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
    let frame = match unsafe { Args::copy_window(args, None, native_exception) } {
        Ok(frame) => frame,
        Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
    };
    unsafe {
        nat_rust_forward_send(
            env, receiver, name, frame.start(), frame.len(), frame.has_keywords(),
            block, public_only, native_exception, payload,
        )
    }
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
