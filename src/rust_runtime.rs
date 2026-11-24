#![no_std]

mod array_drop_while;
mod kernel_tap;

use core::ffi::c_void;

// The success status from rust_runtime.hpp. Exit statuses pass through.
const OK: u32 = 0;

struct RubyExit {
    status: u32,
    payload: u64,
}

type RubyResult<T> = Result<T, RubyExit>;

extern "C" {
    fn nat_rust_yield_one(
        env: *mut c_void,
        block: *mut c_void,
        argument: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> u32;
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

    fn run(&mut self, argument: u64) -> RubyResult<u64> {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_yield_one(
                self.env,
                self.block,
                argument,
                self.native_exception,
                &mut payload,
            )
        };
        if status == OK {
            Ok(payload)
        } else {
            Err(RubyExit { status, payload })
        }
    }
}

unsafe fn write_outcome(outcome: RubyResult<u64>, payload: *mut u64) -> u32 {
    let (status, value) = match outcome {
        Ok(value) => (OK, value),
        Err(exit) => (exit.status, exit.payload),
    };
    unsafe { payload.write(value) };
    status
}
