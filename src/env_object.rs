// The process environment functions behind ENV, called from src/env.rb
// with `__rust_call__`.

use crate::object::Gc;
use crate::{
    array_object::{array_pair, ArrayObject},
    byte_buffer::Bytes,
    gc::GcLock,
    rust_call::{rust_call, CallArgs},
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_void};

extern "C" {
    static environ: *const *const c_char;
    fn getenv(name: *const c_char) -> *const c_char;
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
}

fn create_string(bytes: &[u8]) -> RubyResult<Value> {
    nat_rust_env_string(bytes)
}

// Coerces with to_str and returns the String and a NUL-terminated copy.
fn c_string(env: crate::env::EnvRef, value: Value, kind: &[u8]) -> RubyResult<(Value, Bytes)> {
    let string = coerce_value(env, value, ValueConversion::String)?;
    let pointer = string.to_bits() as *mut c_void;
    let bytes_copy = crate::string_object::string_to_vec(pointer);
    let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
    let mut copy = Bytes::new();
    let mut index = 0;
    while index < length {
        let byte = bytes[index];
        if byte == 0 {
            let mut message = Bytes::new();
            message.extend(b"bad environment variable ");
            message.extend(kind);
            message.extend(b": contains null byte");
            crate::array_packer::argument_error_bytes(env, &message)?;
        }
        copy.push(byte);
        index = index.wrapping_add(1);
    }
    copy.push(0);
    if copy.failed {
        return crate::errors::raise_no_memory();
    }
    Ok((string, copy))
}

fn lookup(name: &Bytes, _lock: &GcLock) -> Option<Bytes> {
    let value = unsafe { getenv(name.as_ptr().cast()) };
    if value.is_null() {
        return None;
    }
    let mut copy = Bytes::new();
    copy.extend(unsafe { core::ffi::CStr::from_ptr(value) }.to_bytes());
    Some(copy)
}

fn read_value(value: Option<Bytes>) -> RubyResult<Value> {
    match value {
        None => Ok(Value::NIL),
        Some(copy) if copy.failed => crate::errors::raise_no_memory(),
        Some(copy) => create_string(&copy),
    }
}

// Use the same lock as Process.fork. Do not allocate Ruby objects or run
// Ruby code while borrowing the native environment.
pub(crate) fn entries(_lock: &GcLock) -> impl Iterator<Item = &[u8]> {
    let mut entry = unsafe { environ };
    core::iter::from_fn(move || {
        if entry.is_null() {
            return None;
        }
        let pair = unsafe { entry.read() };
        if pair.is_null() {
            return None;
        }
        entry = entry.wrapping_add(1);
        Some(unsafe { core::ffi::CStr::from_ptr(pair) }.to_bytes())
    })
}

fn pairs() -> RubyResult<Value> {
    let mut snapshot = Bytes::new();
    {
        let lock = GcLock::new();
        for entry in entries(&lock) {
            snapshot.extend(entry);
            snapshot.push(0);
        }
    }
    if snapshot.failed {
        return crate::errors::raise_no_memory();
    }

    let (_, result) = Gc::<ArrayObject>::create(0)?;
    for entry in snapshot.split_inclusive(|&byte| byte == 0) {
        let text = &entry[..entry.len().wrapping_sub(1)];
        let equals = text.iter().position(|&byte| byte == b'=').unwrap_or(text.len());
        let name = create_string(&text[..equals])?;
        let start = equals.wrapping_add(1).min(text.len());
        let value = create_string(&text[start..])?;
        let pair = array_pair(name, value)?;
        crate::array_object::collect_array_element(result, pair);
    }
    Ok(result)
}

fn env_get(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name")?;
    let value = lookup(&name, &GcLock::new());
    read_value(value)
}

fn env_set(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name")?;
    let value = args.get(1);
    if value.is_nil() {
        let _lock = GcLock::new();
        unsafe { unsetenv(name.as_ptr().cast()) };
        return Ok(value);
    }
    let (_, text) = c_string(env, value, b"value")?;
    let error = {
        let _lock = GcLock::new();
        (unsafe { setenv(name.as_ptr().cast(), text.as_ptr().cast(), 1) } == -1).then(crate::sys::errno)
    };
    if let Some(error) = error {
        return crate::errors::raise_errno_code(env, error);
    }
    Ok(value)
}

fn env_delete(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (_, name) = c_string(env, args.get(0), b"name")?;
    let previous = {
        let lock = GcLock::new();
        let previous = lookup(&name, &lock);
        if previous.as_ref().is_some_and(|copy| !copy.failed) {
            unsafe { unsetenv(name.as_ptr().cast()) };
        }
        previous
    };
    read_value(previous)
}

fn env_name(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    coerce_value(env, args.get(0), ValueConversion::String)
}

fn env_pairs(_: crate::env::EnvRef, _: Value, _: CallArgs) -> RubyResult<Value> {
    pairs()
}

rust_call!(nat_rust_env_get, env_get);
rust_call!(nat_rust_env_set, env_set);
rust_call!(nat_rust_env_delete, env_delete);
rust_call!(nat_rust_env_name, env_name);
rust_call!(nat_rust_env_pairs, env_pairs);

// A String from the environment, in the default internal encoding when there
// is one.
fn nat_rust_env_string(bytes: &[u8]) -> RubyResult<Value> {
    let internal = crate::encoding::nat_rust_encoding_default(1);
    let encoding =
        if Value::from_bits(internal as u64).is_nil() || internal.is_null() { crate::string_object::utf8_encoding() } else { internal };
    crate::string_object::string_from_slice(bytes, encoding)
}
