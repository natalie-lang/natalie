// The process environment functions behind ENV, called from src/env.rb
// with `__rust_call__`.

use crate::{
    array_object::{array_pair, ArrayHandle},
    rust_call::{rust_call, CallArgs},
    array_packer::pack_argument_error_status,
    byte_buffer::Bytes,
    read_outcome, read_value_outcome,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

extern "C" {
    static environ: *const *const c_char;
    fn getenv(name: *const c_char) -> *const c_char;
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn create_string(bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_string(bytes, length, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

// Coerces with to_str and returns the String and a NUL-terminated copy.
fn c_string(env: *mut c_void, value: Value, kind: &[u8], native_exception: *mut c_void) -> RubyResult<(Value, Bytes)> {
    let string = coerce_value(env, value, ValueConversion::String, native_exception)?;
    let pointer = string.to_bits() as *mut c_void;
    let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    let mut copy = Bytes::new();
    let mut index = 0;
    while index < length {
        let byte = unsafe { bytes.wrapping_add(index).read() };
        if byte == 0 {
            let mut message = Bytes::new();
            message.extend(b"bad environment variable ");
            message.extend(kind);
            message.extend(b": contains null byte");
            let mut detail = 0;
            let status = unsafe {
                pack_argument_error_status(env, message.data.cast(), message.length, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        copy.push(byte);
        index = index.wrapping_add(1);
    }
    copy.push(0);
    Ok((string, copy))
}

fn lookup(name: &Bytes, native_exception: *mut c_void) -> RubyResult<Value> {
    let value = unsafe { getenv(name.data.cast()) };
    if value.is_null() {
        return Ok(Value::NIL);
    }
    create_string(value.cast(), unsafe { strlen(value) }, native_exception)
}

fn pairs(native_exception: *mut c_void) -> RubyResult<Value> {
    let (_, result) = ArrayHandle::create(0, native_exception)?;
    let mut entry = unsafe { environ };
    if entry.is_null() {
        return Ok(result);
    }
    loop {
        let pair = unsafe { entry.read() };
        if pair.is_null() {
            return Ok(result);
        }
        let length = unsafe { strlen(pair) };
        let bytes = pair.cast::<u8>();
        let mut equals = 0;
        while equals < length && unsafe { bytes.wrapping_add(equals).read() } != b'=' {
            equals = equals.wrapping_add(1);
        }
        let name = create_string(bytes, equals, native_exception)?;
        let start = (equals.wrapping_add(1)).min(length);
        let value = create_string(bytes.wrapping_add(start), length.wrapping_sub(start), native_exception)?;
        let pair = array_pair(name, value, native_exception)?;
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(result, pair, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        entry = entry.wrapping_add(1);
    }
}

fn env_get(env: *mut c_void, _: Value, args: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name", native_exception)?;
    lookup(&name, native_exception)
}

fn env_set(env: *mut c_void, _: Value, args: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name", native_exception)?;
    let value = args.get(1);
    if value.is_nil() {
        unsafe { unsetenv(name.data.cast()) };
        return Ok(value);
    }
    let (_, text) = c_string(env, value, b"value", native_exception)?;
    if unsafe { setenv(name.data.cast(), text.data.cast(), 1) } == -1 {
        let mut detail = 0;
        let status = unsafe { nat_rust_env_errno(env, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }
    Ok(value)
}

fn env_delete(env: *mut c_void, _: Value, args: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name", native_exception)?;
    let previous = lookup(&name, native_exception)?;
    if !previous.is_nil() {
        unsafe { unsetenv(name.data.cast()) };
    }
    Ok(previous)
}

fn env_name(env: *mut c_void, _: Value, args: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    coerce_value(env, args.get(0), ValueConversion::String, native_exception)
}

fn env_pairs(_: *mut c_void, _: Value, _: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    pairs(native_exception)
}

rust_call!(nat_rust_env_get, env_get);
rust_call!(nat_rust_env_set, env_set);
rust_call!(nat_rust_env_delete, env_delete);
rust_call!(nat_rust_env_name, env_name);
rust_call!(nat_rust_env_pairs, env_pairs);

// A String from the environment, in the default internal encoding when there
// is one.
unsafe fn nat_rust_env_string(bytes: *const u8, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let internal = crate::encoding::nat_rust_encoding_default(1);
    let encoding = if Value::from_bits(internal as u64).is_nil() || internal.is_null() { crate::string_object::utf8_encoding() } else { internal };
    unsafe { crate::write_value_outcome(crate::string_object::string_from_bytes(bytes, length, encoding, native_exception), payload) }
}
