#![no_std]

// dlopen and the few function signatures lib/fiddle.rb supports.
// Fiddle::Handle and Fiddle::Pointer are native data objects holding a
// dlopen handle and an address.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    integer_argument, native_data, native_data_class, set_native_data, string_argument, string_bytes,
    string_from_c_str, utf8_string, CallArgs, RubyResult, Value,
};

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn strlen(text: *const c_char) -> usize;
}

const RTLD_LAZY: c_int = 1;

// A NUL-terminated malloc'd copy of a String.
struct CText(*mut c_char);

impl CText {
    fn new(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Self> {
        let (bytes, length) = string_bytes(string_argument(env, value, ne)?);
        let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
        if copy.is_null() {
            return natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
        }
        unsafe {
            memcpy(copy.cast(), bytes.cast(), length);
            *copy.add(length) = 0;
        }
        Ok(CText(copy.cast()))
    }
}

impl Drop for CText {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

fn native_class(env: *mut c_void, klass: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    native_data_class(env, klass, ne)
}

// [path] opens the library into the receiver, a Handle => nil, or dlerror's
// message when it can't be opened.
fn handle_open(env: *mut c_void, handle: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let path = CText::new(env, args.get(0), ne)?;
    let library = unsafe { dlopen(path.0, RTLD_LAZY) };
    if library.is_null() {
        return string_from_c_str(unsafe { dlerror() }, ne);
    }
    set_native_data(handle, library, None);
    Ok(Value::NIL)
}

fn handle_symbol(env: *mut c_void, handle: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let name = CText::new(env, args.get(0), ne)?;
    Ok(Value::from_fixnum(unsafe { dlsym(native_data(handle), name.0) } as i64))
}

// [pointer, address] stores the address in a Pointer.
fn pointer_set(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = integer_argument(env, args.get(1), ne)?;
    set_native_data(args.get(0), address as usize as *mut c_void, None);
    Ok(args.get(0))
}

fn pointer_address_of(_: *mut c_void, _: Value, args: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(native_data(args.get(0)) as i64))
}

// [length or nil] => the bytes at the receiver's address, up to the first
// NUL when no length is given.
fn pointer_to_s(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = native_data(pointer).cast::<u8>();
    let length =
        if args.get(0).is_nil() { unsafe { strlen(address.cast()) } } else { integer_argument(env, args.get(0), ne)?.max(0) as usize };
    utf8_string(address, length, ne)
}

// [symbol, argument or nil] calls a `void *f(void)`, or a `void *f(void *)`
// when an argument address is given => the result's address.
fn call_pointer(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let symbol = integer_argument(env, args.get(0), ne)? as usize;
    let result = if args.get(1).is_nil() {
        let function: unsafe extern "C" fn() -> *mut c_void = unsafe { core::mem::transmute(symbol) };
        unsafe { function() }
    } else {
        let argument = integer_argument(env, args.get(1), ne)? as usize as *mut c_void;
        let function: unsafe extern "C" fn(*mut c_void) -> *mut c_void = unsafe { core::mem::transmute(symbol) };
        unsafe { function(argument) }
    };
    Ok(Value::from_fixnum(result as i64))
}

fn object_address(_: *mut c_void, _: Value, args: CallArgs, _: *mut c_void) -> RubyResult<Value> {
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
