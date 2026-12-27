// The process environment functions behind ENV, called from src/env.rb
// with `rust_call!`.

use crate::object::Gc;
use crate::{
    array_object::{array_pair, ArrayObject},
    byte_buffer::{ByteResult, Bytes},
    gc::GcLock,
    rust_call::{rust_call, CallArgs},
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use alloc::ffi::CString;
use core::ffi::{c_char, c_int, c_void, CStr};

extern "C" {
    static environ: *const *const c_char;
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
}

fn create_string(bytes: &[u8]) -> RubyResult<Value> {
    nat_rust_env_string(bytes)
}

// Coerces with to_str and returns a NUL-terminated copy.
fn c_string(env: crate::env::EnvRef, value: Value, kind: &[u8]) -> RubyResult<CString> {
    let string = coerce_value(env, value, ValueConversion::String)?;
    let copy = crate::string_object::with_string_bytes(string.to_bits() as *mut c_void, |bytes| -> ByteResult<_> {
        let mut copy = alloc::vec::Vec::new();
        copy.try_reserve_exact(bytes.len().saturating_add(1))?;
        copy.extend_from_slice(bytes);
        Ok(copy)
    })?;
    match CString::new(copy) {
        Ok(text) => Ok(text),
        Err(_) => {
            use crate::errors::Part;
            crate::errors::raise(
                env,
                c"ArgumentError",
                &[Part::Text(b"bad environment variable "), Part::Text(kind), Part::Text(b": contains null byte")],
            )
        }
    }
}

fn lookup(name: &CStr, _lock: &GcLock) -> ByteResult<Option<Bytes>> {
    let value = crate::sys::getenv(name);
    if value.is_null() {
        return Ok(None);
    }
    let mut copy = Bytes::new();
    copy.extend(unsafe { CStr::from_ptr(value) }.to_bytes())?;
    Ok(Some(copy))
}

fn read_value(value: ByteResult<Option<Bytes>>) -> RubyResult<Value> {
    match value? {
        None => Ok(Value::NIL),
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
        Some(unsafe { CStr::from_ptr(pair) }.to_bytes())
    })
}

fn pairs() -> RubyResult<Value> {
    let mut snapshot = Bytes::new();
    (|| -> ByteResult<()> {
        let lock = GcLock::new();
        for entry in entries(&lock) {
            snapshot.extend(entry)?;
            snapshot.push(0)?;
        }
        Ok(())
    })()?;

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
    let name = c_string(env, args.get(0), b"name")?;
    let value = lookup(&name, &GcLock::new());
    read_value(value)
}

fn env_set(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    let name = c_string(env, args.get(0), b"name")?;
    let value = args.get(1);
    if value.is_nil() {
        let _lock = GcLock::new();
        unsafe { unsetenv(name.as_ptr()) };
        return Ok(value);
    }
    let text = c_string(env, value, b"value")?;
    let error = {
        let _lock = GcLock::new();
        (unsafe { setenv(name.as_ptr(), text.as_ptr(), 1) } == -1).then(crate::sys::errno)
    };
    if let Some(error) = error {
        return crate::errors::raise_errno_code(env, error);
    }
    Ok(value)
}

fn env_delete(env: crate::env::EnvRef, _: Value, args: CallArgs) -> RubyResult<Value> {
    let name = c_string(env, args.get(0), b"name")?;
    let previous = {
        let lock = GcLock::new();
        let previous = lookup(&name, &lock);
        if matches!(previous, Ok(Some(_))) {
            unsafe { unsetenv(name.as_ptr()) };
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
    let internal = crate::encoding::nat_rust_default_internal_encoding();
    let encoding =
        if Value::from_bits(internal as u64).is_nil() || internal.is_null() { crate::string_object::utf8_encoding() } else { internal };
    crate::string_object::string_from_slice(bytes, encoding)
}
