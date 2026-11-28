// Functions behind `__rust_call__('nat_rust_name', args)` macros, which
// need `require 'natalie/inline'`. The compiler calls the named function
// directly through nat_llvm_rust_call_checked, so no Ruby method is defined.

use crate::Value;
use core::ffi::c_void;

// The positional arguments of one call.
#[derive(Clone, Copy)]
pub struct CallArgs {
    values: *const Value,
    count: usize,
}

impl CallArgs {
    /// # Safety
    ///
    /// `values` points to `count` live values, or `count` is zero.
    pub unsafe fn new(values: *const Value, count: usize) -> Self {
        Self { values, count }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    // Missing arguments read as nil.
    pub fn get(&self, index: usize) -> Value {
        if index < self.count {
            unsafe { self.values.wrapping_add(index).read() }
        } else {
            Value::NIL
        }
    }
}

pub type CallBody = fn(*mut c_void, Value, CallArgs, *mut c_void) -> crate::RubyResult<Value>;

// Defines the exported entry point for a `__rust_call__` target. The body receives the
// environment, the caller's self, the arguments, and the native exception
// slot.
#[macro_export]
macro_rules! rust_call {
    ($export:ident, $body:expr) => {
        /// # Safety
        ///
        /// The environment and argument values are live, and both outcome
        /// slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export(
            env: *mut core::ffi::c_void, receiver: $crate::ext::Value, values: *const $crate::ext::Value, count: usize,
            native_exception: *mut core::ffi::c_void, payload: *mut u64,
        ) -> $crate::ext::Status {
            let body: $crate::ext::CallBody = $body;
            let args = unsafe { $crate::ext::CallArgs::new(values, count) };
            unsafe { $crate::ext::write_value_outcome(body(env, receiver, args, native_exception), payload) }
        }
    };
}

pub(crate) use rust_call;

fn rbconfig_populate_sizes(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> crate::RubyResult<Value> {
    use core::ffi::{c_char, c_double, c_float, c_int, c_long, c_short};
    use core::mem::size_of;
    let (sizes, limits) = (args.get(0), args.get(1));
    let store = |hash: Value, key: &core::ffi::CStr, value: i64| -> crate::RubyResult<()> {
        let key = crate::format_start(key, ne)?;
        let value = crate::integer_methods::box_integer_magnitude(value.unsigned_abs(), value < 0, ne)?;
        crate::send_with_arguments(env, hash, c"[]=", &[key, value], ne)?;
        Ok(())
    };
    store(sizes, c"double", size_of::<c_double>() as i64)?;
    store(sizes, c"float", size_of::<c_float>() as i64)?;
    store(sizes, c"int", size_of::<c_int>() as i64)?;
    store(sizes, c"long", size_of::<c_long>() as i64)?;
    store(sizes, c"short", size_of::<c_short>() as i64)?;
    store(sizes, c"void*", size_of::<*const c_void>() as i64)?;
    store(limits, c"CHAR_MIN", c_char::MIN as i64)?;
    store(limits, c"CHAR_MAX", c_char::MAX as i64)?;
    store(limits, c"SHRT_MIN", c_short::MIN as i64)?;
    store(limits, c"SHRT_MAX", c_short::MAX as i64)?;
    store(limits, c"INT_MIN", c_int::MIN as i64)?;
    store(limits, c"INT_MAX", c_int::MAX as i64)?;
    store(limits, c"LONG_MIN", c_long::MIN as i64)?;
    store(limits, c"LONG_MAX", c_long::MAX as i64)?;
    store(limits, c"FIXNUM_MIN", (c_long::MIN >> 1) as i64)?;
    store(limits, c"FIXNUM_MAX", (c_long::MAX >> 1) as i64)?;
    Ok(Value::NIL)
}

rust_call!(nat_rust_rbconfig_populate_sizes, rbconfig_populate_sizes);

// Sets a constant whose value a C sidecar exported, unless the platform
// doesn't define it. The value arrives as two 32-bit halves so it fits in
// fixnum arguments: [name, high, low, unsigned, defined].
fn define_native_constant(env: *mut c_void, module: Value, args: CallArgs, ne: *mut c_void) -> crate::RubyResult<Value> {
    if args.get(4).as_fixnum() != Some(1) {
        return Ok(Value::NIL);
    }
    let high = args.get(1).as_fixnum().unwrap_or(0) as u64;
    let low = args.get(2).as_fixnum().unwrap_or(0) as u64;
    let bits = (high << 32) | low;
    let value = if args.get(3).as_fixnum() == Some(1) {
        crate::integer_methods::box_integer_magnitude(bits, false, ne)?
    } else {
        let signed = bits as i64;
        crate::integer_methods::box_integer_magnitude(signed.unsigned_abs(), signed < 0, ne)?
    };
    crate::send_with_arguments(env, module, c"const_set", &[args.get(0), value], ne)
}

rust_call!(nat_rust_define_native_constant, define_native_constant);

// A heap Env whose lexical parent is `env`'s caller.
unsafe fn nat_rust_env_create_for_caller(env: *mut c_void) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    crate::env::nat_rust_allocate_env(unsafe { crate::env::caller_environment(env) })
}

// A malloc'd Value slot holding nil, which FFI::Pointer#free releases.
unsafe fn nat_rust_new_value_cell() -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn malloc(size: usize) -> *mut c_void;
    }
    let slot = unsafe { malloc(core::mem::size_of::<Value>()) }.cast::<Value>();
    if slot.is_null() {
        unsafe { abort() };
    }
    unsafe { slot.write(Value::NIL) };
    slot.cast()
}

// FFI::Pointer.from_env, .new_env, and .new_value for the REPL: the address
// of the caller's env, of a new env whose outer env is the caller's, and of
// a new heap Value cell.
rust_call!(nat_rust_ffi_caller_env, |env, _, _, _| {
    Ok(Value::from_fixnum(unsafe { crate::env::caller_environment(env) } as i64))
});
rust_call!(nat_rust_ffi_new_env, |env, _, _, _| Ok(Value::from_fixnum(unsafe { nat_rust_env_create_for_caller(env) } as i64)));
rust_call!(nat_rust_ffi_new_value, |_, _, _, _| Ok(Value::from_fixnum(unsafe { nat_rust_new_value_cell() } as i64)));
