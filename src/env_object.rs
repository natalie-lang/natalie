// The process environment primitives behind ENV. The rest of ENV is Ruby in
// src/env.rb.

use crate::{
    array_object::{array_pair, ArrayHandle},
    array_packer::nat_rust_pack_argument_error,
    byte_buffer::Bytes,
    read_outcome, read_value_outcome,
    value::{coerce_value, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

extern "C" {
    static environ: *const *const c_char;
    fn getenv(name: *const c_char) -> *const c_char;
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_env_string(bytes: *const u8, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status;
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
    let (bytes, length) = unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) };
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
                nat_rust_pack_argument_error(env, message.data.cast(), message.length, native_exception, &mut detail)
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

// Keep these tags in sync with rust_runtime.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native binding selects the operation.
pub(crate) enum EnvOperation {
    Get,
    Set,
    Delete,
    Name,
    Pairs,
}

fn operate(
    env: *mut c_void, operation: EnvOperation, name: Value, value: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    match operation {
        EnvOperation::Pairs => pairs(native_exception),
        EnvOperation::Name => coerce_value(env, name, ValueConversion::String, native_exception),
        EnvOperation::Get => {
            let (_, name) = c_string(env, name, b"name", native_exception)?;
            lookup(&name, native_exception)
        }
        EnvOperation::Delete => {
            let (_, name) = c_string(env, name, b"name", native_exception)?;
            let previous = lookup(&name, native_exception)?;
            if !previous.is_nil() {
                unsafe { unsetenv(name.data.cast()) };
            }
            Ok(previous)
        }
        EnvOperation::Set => {
            let (_, name) = c_string(env, name, b"name", native_exception)?;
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
    }
}

/// # Safety
///
/// The environment and values are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_operation(
    env: *mut c_void, operation: EnvOperation, name: Value, value: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(operate(env, operation, name, value, native_exception), payload) }
}
