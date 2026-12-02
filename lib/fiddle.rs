#![no_std]

// dlopen and the few function signatures lib/fiddle.rb supports.
// Fiddle::Handle and Fiddle::Pointer are native data objects holding a
// dlopen handle and an address.

use core::ffi::c_void;
use natalie_runtime::ext::{
    integer_argument, native_data, native_data_class, set_native_data, string_argument, utf8_string, with_string_bytes, CallArgs, Env,
    RubyResult, Value,
};

// The dl and libc calls, wrapped to take and return C strings the Rust
// side owns.
mod sys {
    use core::ffi::{c_char, c_int, c_void, CStr};

    extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
    }

    const RTLD_LAZY: c_int = 1;

    pub(super) struct NoMemory;

    // A NUL-terminated copy of some bytes on the C heap.
    pub(super) struct CText(*mut c_char);

    impl CText {
        pub(super) fn new(bytes: &[u8]) -> Result<Self, NoMemory> {
            // SAFETY: malloc has no preconditions.
            let copy = unsafe { malloc(bytes.len().wrapping_add(1)) }.cast::<u8>();
            if copy.is_null() {
                return Err(NoMemory);
            }
            // SAFETY: `copy` has room for the bytes and a NUL.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
                copy.add(bytes.len()).write(0);
            }
            Ok(CText(copy.cast()))
        }

        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: `new` ended the copy with a NUL.
            unsafe { CStr::from_ptr(self.0) }
        }
    }

    impl Drop for CText {
        fn drop(&mut self) {
            // SAFETY: `self.0` is this copy's own allocation.
            unsafe { free(self.0.cast()) };
        }
    }

    /// A handle for the library at `path`, or null. Handles are never
    /// closed, since functions and pointers taken from them may outlive
    /// the Handle object.
    pub(super) fn open(path: &CStr) -> *mut c_void {
        // SAFETY: `path` is NUL-terminated.
        unsafe { dlopen(path.as_ptr(), RTLD_LAZY) }
    }

    /// The address of `name` in the library `handle` came from `open`
    /// (null for none), or null.
    pub(super) fn symbol(handle: *mut c_void, name: &CStr) -> *mut c_void {
        // SAFETY: the handle is null or one dlopen returned, never closed,
        // and `name` is NUL-terminated.
        unsafe { dlsym(handle, name.as_ptr()) }
    }

    /// A copy of the thread's last dl error message, if any.
    pub(super) fn error() -> Option<Result<CText, NoMemory>> {
        // SAFETY: no preconditions.
        let message = unsafe { dlerror() };
        if message.is_null() {
            return None;
        }
        // SAFETY: dlerror returns a NUL-terminated string valid until the next dl call.
        Some(CText::new(unsafe { CStr::from_ptr(message) }.to_bytes()))
    }
}

// Raw memory and function calls at addresses Ruby code supplies. Fiddle
// exists to do this, so these trust their callers.
mod raw {
    use core::ffi::{c_char, c_void, CStr};

    /// The bytes at `address`: `length` of them, or up to the first NUL.
    ///
    /// # Safety
    ///
    /// `address` points to that many readable bytes, which stay unchanged
    /// while the slice is used.
    pub(super) unsafe fn bytes<'a>(address: *const u8, length: Option<usize>) -> &'a [u8] {
        match length {
            // SAFETY: the caller vouches for the NUL-terminated string.
            None => unsafe { CStr::from_ptr(address.cast::<c_char>()) }.to_bytes(),
            // SAFETY: the caller vouches for `length` bytes.
            Some(length) => unsafe { natalie_runtime::ext::bytes_at(address, length) },
        }
    }

    /// Calls the function at `symbol` as `void *f(void)`, or as
    /// `void *f(void *)` when given an argument.
    ///
    /// # Safety
    ///
    /// `symbol` is the address of a C function with that signature.
    pub(super) unsafe fn call(symbol: usize, argument: Option<*mut c_void>) -> *mut c_void {
        match argument {
            None => {
                // SAFETY: the caller vouches for the signature.
                let function: unsafe extern "C" fn() -> *mut c_void = unsafe { core::mem::transmute(symbol) };
                // SAFETY: as above.
                unsafe { function() }
            }
            Some(argument) => {
                // SAFETY: the caller vouches for the signature.
                let function: unsafe extern "C" fn(*mut c_void) -> *mut c_void = unsafe { core::mem::transmute(symbol) };
                // SAFETY: as above.
                unsafe { function(argument) }
            }
        }
    }
}

use sys::CText;

fn no_memory<T>(env: Env) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

fn c_text(env: Env, value: Value) -> RubyResult<CText> {
    let string = string_argument(env, value)?;
    match with_string_bytes(string, CText::new) {
        Ok(text) => Ok(text),
        Err(sys::NoMemory) => no_memory(env),
    }
}

fn native_class(env: Env, klass: Value, _: CallArgs) -> RubyResult<Value> {
    native_data_class(env, klass)
}

// [path] opens the library into the receiver, a Handle => nil, or dlerror's
// message when it can't be opened.
fn handle_open(env: Env, handle: Value, args: CallArgs) -> RubyResult<Value> {
    let path = c_text(env, args.get(0))?;
    let library = sys::open(path.as_c_str());
    if library.is_null() {
        return match sys::error() {
            Some(Ok(message)) => utf8_string(message.as_c_str().to_bytes()),
            Some(Err(sys::NoMemory)) => no_memory(env),
            None => utf8_string(&[]),
        };
    }
    set_native_data(handle, library, None);
    Ok(Value::NIL)
}

fn handle_symbol(env: Env, handle: Value, args: CallArgs) -> RubyResult<Value> {
    let name = c_text(env, args.get(0))?;
    Ok(Value::from_fixnum(sys::symbol(native_data(handle), name.as_c_str()) as i64))
}

// [pointer, address] stores the address in a Pointer.
fn pointer_set(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let address = integer_argument(env, args.get(1))?;
    set_native_data(args.get(0), address as usize as *mut c_void, None);
    Ok(args.get(0))
}

fn pointer_address_of(_: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_fixnum(native_data(args.get(0)) as i64))
}

// [length or nil] => the bytes at the receiver's address, up to the first
// NUL when no length is given.
fn pointer_to_s(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let address = native_data(pointer).cast::<u8>();
    let length = if args.get(0).is_nil() { None } else { Some(integer_argument(env, args.get(0))?.max(0) as usize) };
    // SAFETY: Fiddle::Pointer reads whatever address Ruby code gave it.
    utf8_string(unsafe { raw::bytes(address, length) })
}

// [symbol, argument or nil] calls a `void *f(void)`, or a `void *f(void *)`
// when an argument address is given => the result's address.
fn call_pointer(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let symbol = integer_argument(env, args.get(0))? as usize;
    let argument = if args.get(1).is_nil() { None } else { Some(integer_argument(env, args.get(1))? as usize as *mut c_void) };
    // SAFETY: Fiddle::Function calls whatever symbol Ruby code gave it.
    let result = unsafe { raw::call(symbol, argument) };
    Ok(Value::from_fixnum(result as i64))
}

fn object_address(_: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_fixnum(args.get(0).to_bits() as i64))
}

natalie_runtime::rust_call!(nat_rust_fiddle_native_class, native_class);
natalie_runtime::rust_call!(nat_rust_fiddle_handle_open, handle_open);
natalie_runtime::rust_call!(nat_rust_fiddle_handle_symbol, handle_symbol);
natalie_runtime::rust_call!(nat_rust_fiddle_pointer_set, pointer_set);
natalie_runtime::rust_call!(nat_rust_fiddle_pointer_address_of, pointer_address_of);
natalie_runtime::rust_call!(nat_rust_fiddle_pointer_to_s, pointer_to_s);
natalie_runtime::rust_call!(nat_rust_fiddle_call_pointer, call_pointer);
natalie_runtime::rust_call!(nat_rust_fiddle_object_address, object_address);
