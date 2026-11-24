#![no_std]

mod array_drop_while;
mod kernel_loop;
mod kernel_tap;

use core::ffi::c_void;

// Keep the C ABI tags in sync with rust_runtime.hpp.
#[repr(u32)]
pub(crate) enum Status {
    Ok = 0,
    RubyException = 1,
    RubyThrow = 2,
    NativeException = 3,
}

enum RubyExit {
    Exception(u64),
    Throw(u64),
    NativeException,
}

type RubyResult<T> = Result<T, RubyExit>;

extern "C" {
    fn nat_rust_yield(
        env: *mut c_void,
        block: *mut c_void,
        argument: *const u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

struct Block {
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
}

impl Block {
    // The handles must be valid whenever the block is called, and the
    // exception slot must point to an initialized C++ std::exception_ptr.
    unsafe fn new(env: *mut c_void, block: *mut c_void, native_exception: *mut c_void) -> Self {
        Self {
            env,
            block,
            native_exception,
        }
    }

    fn run(&mut self, argument: Option<u64>) -> RubyResult<u64> {
        let argument = argument.as_ref().map_or(core::ptr::null(), |value| value);
        let mut payload = 0;
        let status = unsafe {
            nat_rust_yield(
                self.env,
                self.block,
                argument,
                self.native_exception,
                &mut payload,
            )
        };
        read_outcome(status, payload)
    }
}

fn read_outcome(status: Status, payload: u64) -> RubyResult<u64> {
    match status {
        Status::Ok => Ok(payload),
        Status::RubyException => Err(RubyExit::Exception(payload)),
        Status::RubyThrow => Err(RubyExit::Throw(payload)),
        Status::NativeException => Err(RubyExit::NativeException),
    }
}

unsafe fn write_outcome(outcome: RubyResult<u64>, payload: *mut u64) -> Status {
    let (status, value) = match outcome {
        Ok(value) => (Status::Ok, value),
        Err(RubyExit::Exception(exception)) => (Status::RubyException, exception),
        Err(RubyExit::Throw(jump)) => (Status::RubyThrow, jump),
        Err(RubyExit::NativeException) => (Status::NativeException, 0),
    };
    unsafe { payload.write(value) };
    status
}
