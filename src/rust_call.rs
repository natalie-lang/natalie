// Functions behind `__rust_call__('nat_rust_name', args)` macros, which
// need `require 'natalie/inline'`. The compiler calls the named function
// directly through nat_llvm_rust_call_checked, so no Ruby method is defined.

use crate::Value;
use core::ffi::c_void;

// The positional arguments of one call.
#[derive(Clone, Copy)]
pub(crate) struct CallArgs {
    values: *const Value,
    count: usize,
}

impl CallArgs {
    /// # Safety
    ///
    /// `values` points to `count` live values, or `count` is zero.
    pub(crate) unsafe fn new(values: *const Value, count: usize) -> Self {
        Self { values, count }
    }

    // Missing arguments read as nil.
    pub(crate) fn get(&self, index: usize) -> Value {
        if index < self.count {
            unsafe { self.values.wrapping_add(index).read() }
        } else {
            Value::NIL
        }
    }
}

pub(crate) type CallBody = fn(*mut c_void, Value, CallArgs, *mut c_void) -> crate::RubyResult<Value>;

// Defines the exported entry point for a `__rust_call__` target. The body receives the
// environment, the caller's self, the arguments, and the native exception
// slot.
macro_rules! rust_call {
    ($export:ident, $body:expr) => {
        /// # Safety
        ///
        /// The environment and argument values are live, and both outcome
        /// slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export(
            env: *mut core::ffi::c_void, receiver: crate::Value, values: *const crate::Value, count: usize,
            native_exception: *mut core::ffi::c_void, payload: *mut u64,
        ) -> crate::Status {
            let body: crate::rust_call::CallBody = $body;
            let args = unsafe { crate::rust_call::CallArgs::new(values, count) };
            unsafe { crate::write_value_outcome(body(env, receiver, args, native_exception), payload) }
        }
    };
}

pub(crate) use rust_call;
