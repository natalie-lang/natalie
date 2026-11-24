#![no_std]

mod args;
mod array_object;
mod array_storage;
mod block;
mod bsearch;
mod constant;
mod gc;
mod hash_object;
mod kernel_module;
mod llvm_runtime;
mod method;
mod module_object;
mod object;
mod value;

use args::{Args, ArgsSource};
use core::ffi::c_void;
use value::Value;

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
    fn nat_rust_compare_values(
        env: *mut c_void,
        left: Value,
        right: Value,
        comparison: Comparison,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_visit_cell(
        visitor: *mut c_void,
        child: *const c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_visit_value(
        visitor: *mut c_void,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_yield(
        env: *mut c_void,
        block: *mut c_void,
        start: usize,
        count: usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_warn_block_overrides_default(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_enter_exception(env: *mut c_void, exception: u64, in_ensure: bool) -> *mut c_void;
    fn nat_rust_restore_exception(env: *mut c_void, previous: *mut c_void);
}

struct ExceptionScope {
    env: *mut c_void,
    previous: *mut c_void,
}

impl ExceptionScope {
    // The environment and exception must stay live until the scope is dropped.
    unsafe fn enter(env: *mut c_void, exception: u64, in_ensure: bool) -> Self {
        let previous = unsafe { nat_rust_enter_exception(env, exception, in_ensure) };
        Self { env, previous }
    }
}

impl Drop for ExceptionScope {
    fn drop(&mut self) {
        unsafe { nat_rust_restore_exception(self.env, self.previous) };
    }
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

    fn run(&mut self, arguments: &[Value]) -> RubyResult<Value> {
        let source = ArgsSource::tagged(arguments);
        let args = unsafe { Args::push(&source, arguments.len(), false, self.native_exception) }?;
        let mut payload = 0;
        let status = unsafe {
            nat_rust_yield(
                self.env,
                self.block,
                args.start(),
                args.len(),
                self.native_exception,
                &mut payload,
            )
        };
        read_value_outcome(status, payload)
    }

    fn warn_overrides_default(&self) -> RubyResult<()> {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_warn_block_overrides_default(self.env, self.native_exception, &mut payload)
        };
        read_outcome(status, payload).map(|_| ())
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

fn read_value_outcome(status: Status, payload: u64) -> RubyResult<Value> {
    read_outcome(status, payload).map(Value::from_bits)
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

unsafe fn write_value_outcome(outcome: RubyResult<Value>, payload: *mut u64) -> Status {
    unsafe { write_outcome(outcome.map(Value::to_bits), payload) }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
enum Comparison {
    Equal,
    Eql,
    Order,
}

#[repr(C)]
pub(crate) struct ComparisonFrame {
    left: *mut c_void,
    right: *mut c_void,
    comparison: Comparison,
    previous: *const ComparisonFrame,
}

struct ComparisonScope {
    slot: *mut *const ComparisonFrame,
    previous: *const ComparisonFrame,
}

impl Drop for ComparisonScope {
    fn drop(&mut self) {
        unsafe { self.slot.write(self.previous) };
    }
}

// The slot belongs to the current fiber and contains only frames still on
// its stack. Nested comparisons can read these immutable frames while the
// outer comparison calls back into Ruby.
unsafe fn with_comparison<T>(
    slot: *mut *const ComparisonFrame,
    left: *mut c_void,
    right: *mut c_void,
    comparison: Comparison,
    compare: impl FnOnce(bool) -> T,
) -> T {
    let previous = unsafe { slot.read() };
    let mut current = previous;
    while let Some(frame) = unsafe { current.as_ref() } {
        if frame.left == left && frame.right == right && frame.comparison == comparison {
            return compare(true);
        }
        current = frame.previous;
    }

    let frame = ComparisonFrame {
        left: left,
        right: right,
        comparison,
        previous,
    };
    unsafe { slot.write(&frame) };
    let _scope = ComparisonScope { slot, previous };
    compare(false)
}

fn compare_elements(
    env: *mut c_void,
    native_exception: *mut c_void,
    left: Value,
    right: Value,
    comparison: Comparison,
) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe {
        nat_rust_compare_values(env, left, right, comparison, native_exception, &mut payload)
    };
    read_value_outcome(status, payload)
}

fn elements_equal(
    env: *mut c_void,
    native_exception: *mut c_void,
    left: Value,
    right: Value,
    comparison: Comparison,
) -> RubyResult<bool> {
    if left.to_bits() == right.to_bits() {
        return Ok(true);
    }
    Ok(compare_elements(env, native_exception, left, right, comparison)?.is_truthy())
}
