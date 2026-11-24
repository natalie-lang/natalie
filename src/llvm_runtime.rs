use crate::{
    read_outcome, read_value_outcome, write_value_outcome, RubyExit, RubyResult, Status, Value,
};
use core::ffi::c_void;

type Callback = unsafe extern "C" fn(
    *mut c_void,
    Value,
    *mut c_void,
    *mut c_void,
    *mut u64,
    *mut c_void,
    *mut u64,
) -> Status;

extern "C" {
    fn nat_rust_call_region(
        env: *mut c_void,
        receiver: Value,
        args: *mut c_void,
        block: *mut c_void,
        callback: Callback,
        frame: *mut u64,
        exception: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_enter_exception(env: *mut c_void, exception: u64, in_ensure: bool) -> *mut c_void;
    fn nat_rust_restore_exception(env: *mut c_void, previous: *mut c_void);
    pub(crate) fn nat_rust_matches_jump(exception: u64, point: i64) -> bool;
    fn nat_rust_set_rescued(rescued: bool);
}

/// # Safety
///
/// When the status is a Ruby exception, the payload points to a live exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_matches_file_return(
    status: Status,
    payload: u64,
    point: i64,
) -> bool {
    matches!(read_outcome(status, payload), Err(RubyExit::Exception(exception))
        if unsafe { nat_rust_matches_jump(exception, point) })
}

// Keep these values in sync with the LLVM switch and C++ bridge.
#[repr(u64)]
pub(crate) enum LoopBranch {
    Continue = 0,
    Break = 1,
    Next = 2,
    Redo = 3,
}

/// # Safety
///
/// The bridge supplies a live Ruby exception for the duration of the call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_loop_branch(
    exception: u64,
    break_point: i64,
    next_point: i64,
    redo_point: i64,
) -> LoopBranch {
    if unsafe { nat_rust_matches_jump(exception, break_point) } {
        LoopBranch::Break
    } else if unsafe { nat_rust_matches_jump(exception, next_point) } {
        LoopBranch::Next
    } else if unsafe { nat_rust_matches_jump(exception, redo_point) } {
        LoopBranch::Redo
    } else {
        LoopBranch::Continue
    }
}

struct ExceptionScope {
    env: *mut c_void,
    previous: *mut c_void,
}

impl Drop for ExceptionScope {
    fn drop(&mut self) {
        unsafe { nat_rust_restore_exception(self.env, self.previous) };
    }
}

// All handles are supplied by the LLVM bridge and remain valid until it returns.
struct Region {
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    frame: *mut u64,
    native_exception: *mut c_void,
}

impl Region {
    fn call(&self, callback: Callback, exception: u64, payload: &mut u64) -> RubyResult<Value> {
        let status = unsafe {
            nat_rust_call_region(
                self.env,
                self.receiver,
                self.args,
                self.block,
                callback,
                self.frame,
                exception,
                self.native_exception,
                payload,
            )
        };
        read_value_outcome(status, *payload)
    }

    fn enter_exception(&self, exception: u64, in_ensure: bool) -> ExceptionScope {
        let previous = unsafe { nat_rust_enter_exception(self.env, exception, in_ensure) };
        ExceptionScope {
            env: self.env,
            previous,
        }
    }

    fn rescue(
        &self,
        body: Callback,
        handler: Callback,
        retry_point: i64,
        payload: &mut u64,
    ) -> RubyResult<Value> {
        loop {
            let exception = match self.call(body, 0, payload) {
                Ok(value) => {
                    unsafe { nat_rust_set_rescued(false) };
                    return Ok(value);
                }
                Err(RubyExit::Exception(exception)) => exception,
                Err(exit) => return Err(exit),
            };

            let _scope = self.enter_exception(exception, false);
            match self.call(handler, exception, payload) {
                Ok(value) => {
                    unsafe { nat_rust_set_rescued(true) };
                    return Ok(value);
                }
                Err(RubyExit::Exception(jump))
                    if unsafe { nat_rust_matches_jump(jump, retry_point) } =>
                {
                    continue;
                }
                Err(exit) => return Err(exit),
            }
        }
    }

    fn ensure(&self, body: Callback, handler: Callback, payload: &mut u64) -> RubyResult<Value> {
        let pending = match self.call(body, 0, payload) {
            Ok(value) => {
                // LLVM runs the normal-completion copy of ensure.
                unsafe { nat_rust_set_rescued(false) };
                return Ok(value);
            }
            Err(RubyExit::NativeException) => return Err(RubyExit::NativeException),
            Err(exit) => exit,
        };
        let (exception, _scope) = match pending {
            RubyExit::Exception(exception) => (exception, Some(self.enter_exception(exception, true))),
            _ => (0, None),
        };

        // Keep the pending exit in the caller's GC-visible slot during cleanup.
        let mut replacement = 0;
        self.call(handler, exception, &mut replacement)?;
        if exception != 0 {
            unsafe { nat_rust_set_rescued(true) };
        }
        Err(pending)
    }
}

/// # Safety
///
/// The bridge supplies live runtime handles, a checked LLVM callback, initialized
/// native exception storage, and valid output slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_probe_defined(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    probe: Callback,
    frame: *mut u64,
    native_exception: *mut c_void,
    payload: *mut u64,
    defined: *mut bool,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let present = match region.call(probe, 0, unsafe { &mut *payload }) {
        Ok(_) => true,
        Err(RubyExit::Exception(_)) => false,
        Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
    };
    unsafe { defined.write(present) };
    Status::Ok
}

/// # Safety
///
/// The bridge supplies live runtime handles, callbacks matching the checked
/// LLVM ABI, initialized native exception storage and an initialized payload
/// slot owned by this call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_rescue_region(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    retry_point: i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let outcome = region.rescue(body, handler, retry_point, unsafe { &mut *payload });
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The bridge supplies live runtime handles, callbacks matching the checked
/// LLVM ABI, initialized native exception storage and an initialized payload
/// slot owned by this call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ensure_region(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let outcome = region.ensure(body, handler, unsafe { &mut *payload });
    unsafe { write_value_outcome(outcome, payload) }
}
