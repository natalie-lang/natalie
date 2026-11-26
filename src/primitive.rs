// Functions behind `Primitive.name(args)` calls in the core prelude. The
// compiler calls `nat_rust_primitive_name` directly through
// nat_llvm_rust_primitive_checked, so no Ruby method is defined.

use crate::Value;
use core::ffi::c_void;

// The positional arguments of one primitive call.
#[derive(Clone, Copy)]
pub(crate) struct PrimitiveArgs {
    values: *const Value,
    count: usize,
}

impl PrimitiveArgs {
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

pub(crate) type PrimitiveBody = fn(*mut c_void, Value, PrimitiveArgs, *mut c_void) -> crate::RubyResult<Value>;

// Defines the exported entry point for a primitive. The body receives the
// environment, the caller's self, the arguments, and the native exception
// slot.
macro_rules! primitive {
    ($export:ident, $body:path) => {
        /// # Safety
        ///
        /// The environment and argument values are live, and both outcome
        /// slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export(
            env: *mut core::ffi::c_void, receiver: crate::Value, values: *const crate::Value, count: usize,
            native_exception: *mut core::ffi::c_void, payload: *mut u64,
        ) -> crate::Status {
            let body: crate::primitive::PrimitiveBody = $body;
            let args = unsafe { crate::primitive::PrimitiveArgs::new(values, count) };
            unsafe { crate::write_value_outcome(body(env, receiver, args, native_exception), payload) }
        }
    };
}

pub(crate) use primitive;
