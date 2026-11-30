// Raising Ruby exceptions with messages built in Rust, so native code
// doesn't need a C++ helper for each error it reports.

use core::ffi::{c_void, CStr};

use crate::value::Value;
use crate::{send_with_arguments, RubyExit, RubyResult};

/// One piece of an error message.
pub(crate) enum Part<'a> {
    Text(&'a [u8]),
    CText(&'a CStr),
    /// The value's `inspect`.
    Inspect(Value),
    /// The value's `to_s`.
    Display(Value),
    /// The name of the value's class, or "nil" for nil.
    ClassOf(Value),
    /// The value's `inspect` for nil, true, and false, and otherwise the
    /// name of its class.
    Describe(Value),
    /// Like `Describe`, but symbols are inspected too.
    DescribeSymbol(Value),
    /// A NUL-terminated string.
    CPointer(*const core::ffi::c_char),
    /// UTF-8 bytes at an address.
    Bytes(*const u8, usize),
    Integer(i64),
    Unsigned(u64),
}

pub(crate) fn message(env: crate::env::EnvRef, parts: &[Part]) -> RubyResult<Value> {
    let message = crate::format_start(c"")?;
    for part in parts {
        let piece = match part {
            Part::Text(bytes) => {
                crate::string_object::string_from_bytes(bytes.as_ptr(), bytes.len(), crate::string_object::utf8_encoding())?
            }
            Part::CText(text) => crate::format_start(text)?,
            Part::Bytes(bytes, length) => {
                crate::string_object::string_from_bytes(*bytes, *length, crate::string_object::utf8_encoding())?
            }
            Part::CPointer(text) => crate::ext::string_from_c_str(*text)?,
            Part::Inspect(value) => send_with_arguments(env, *value, c"inspect", &[])?,
            Part::Display(value) => send_with_arguments(env, *value, c"to_s", &[])?,
            Part::ClassOf(value) if value.is_nil() => crate::format_start(c"nil")?,
            Part::ClassOf(value) => class_name(env, *value)?,
            Part::DescribeSymbol(value) if crate::object::type_of(*value) == crate::object::SYMBOL => {
                send_with_arguments(env, *value, c"inspect", &[])?
            }
            Part::Describe(value) | Part::DescribeSymbol(value) if value.is_nil() || value.is_boolean() => {
                send_with_arguments(env, *value, c"inspect", &[])?
            }
            Part::Describe(value) | Part::DescribeSymbol(value) => class_name(env, *value)?,
            Part::Unsigned(number) => {
                let number = crate::integer_methods::box_integer_magnitude(*number, false)?;
                send_with_arguments(env, number, c"to_s", &[])?
            }
            Part::Integer(number) => send_with_arguments(env, Value::from_fixnum(*number), c"to_s", &[])?,
        };
        send_with_arguments(env, message, c"<<", &[piece])?;
    }
    Ok(message)
}

// The value's real class (skipping singleton classes), read directly so
// objects without a `class` method, like BasicObject, work too.
fn class_name(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    send_with_arguments(env, crate::object::real_class(value), c"inspect", &[])
}

/// Raises a NameError for `name`.
pub(crate) fn raise_name_error<T>(env: crate::env::EnvRef, name: Value, parts: &[Part]) -> RubyResult<T> {
    let message = message(env, parts)?;
    let class = crate::top_level_constant(env, c"NameError")?;
    let exception = send_with_arguments(env, class, c"new", &[message, name])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }?;
    Err(RubyExit::Exception(exception.to_bits()))
}

/// Raises the exception class at `path`, a constant path from Object such
/// as `ArgumentError` or `Encoding::CompatibilityError`.
/// Raises NoMemoryError, from code that may have no environment at hand.
pub(crate) fn raise_no_memory<T>() -> RubyResult<T> {
    let mut frame = crate::env::StackEnv::detached();
    raise(frame.as_env(), c"NoMemoryError", &[Part::Text(b"failed to allocate memory")])
}

pub(crate) fn raise<T>(env: crate::env::EnvRef, path: &CStr, parts: &[Part]) -> RubyResult<T> {
    let message = message(env, parts)?;
    let object = crate::top_level_constant(env, c"Object")?;
    let path = crate::format_start(path)?;
    let class = send_with_arguments(env, object, c"const_get", &[path])?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }?;
    Err(RubyExit::Exception(exception.to_bits()))
}


/// Kernel#warn's "warning: " message on $stderr.
pub(crate) fn warn(env: crate::env::EnvRef, parts: &[Part]) -> RubyResult<()> {
    let text = message(env, parts)?;
    warn_message(env, text)
}

// Writes "file:line: warning: message" to $stderr, leaving out the location
// when the frame has none.
fn warn_message(env: crate::env::EnvRef, text: Value) -> RubyResult<()> {
    let (file, line) = crate::env::env_file_line(env);
    let line_parts = [Part::CPointer(file), Part::Text(b":"), Part::Integer(line as i64), Part::Text(b": warning: "), Part::Display(text)];
    let plain_parts = [Part::Text(b"warning: "), Part::Display(text)];
    let full = message(env, if !file.is_null() && line != 0 { &line_parts } else { &plain_parts })?;
    let stderr = crate::read_global(env, c"$stderr")?;
    send_with_arguments(env, stderr, c"puts", &[full]).map(|_| ())
}

/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
pub(crate) unsafe fn nat_rust_env_warn_message(env: crate::env::EnvRef, text: Value, payload: *mut u64) -> crate::Status {
    unsafe { crate::write_value_outcome(warn_message(env, text).map(|()| Value::NIL), payload) }
}

/// A warning shown only when $VERBOSE is truthy.
pub(crate) fn verbose_warn(env: crate::env::EnvRef, parts: &[Part]) -> RubyResult<()> {
    if crate::read_global(env, c"$VERBOSE")?.is_truthy() {
        warn(env, parts)?;
    }
    Ok(())
}

/// A warning shown only when Warning[:deprecated] is truthy.
pub(crate) fn deprecation_warn(env: crate::env::EnvRef, parts: &[Part]) -> RubyResult<()> {
    let warning = crate::top_level_constant(env, c"Warning")?;
    let category = crate::value::intern_method_name(c"deprecated")?;
    if send_with_arguments(env, warning, c"[]", &[category])?.is_truthy() {
        warn(env, parts)?;
    }
    Ok(())
}

// Raises SystemCallError.exception(code), which picks the Errno subclass.
pub(crate) fn raise_errno_code<T>(env: crate::env::EnvRef, code: core::ffi::c_int) -> RubyResult<T> {
    let class = crate::top_level_constant(env, c"SystemCallError")?;
    let error = send_with_arguments(env, class, c"exception", &[Value::from_fixnum(i64::from(code))])?;
    unsafe { crate::env::raise_prepared(env, error.to_bits()) }?;
    Err(crate::RubyExit::Exception(error.to_bits()))
}

/// Raises the SystemCallError for `code`.
///
/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
pub(crate) unsafe fn nat_rust_raise_errno_code(env: crate::env::EnvRef, code: core::ffi::c_int, payload: *mut u64) -> crate::Status {
    unsafe { crate::write_outcome(raise_errno_code::<u64>(env, code), payload) }
}

/// Raises the SystemCallError for the current errno.
///
/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
pub(crate) unsafe fn nat_rust_env_errno(env: crate::env::EnvRef, payload: *mut u64) -> crate::Status {
    let code = crate::ext::last_errno();
    unsafe { nat_rust_raise_errno_code(env, code, payload) }
}

/// Writes raw bytes to standard error, for messages printed just before the
/// process aborts.
pub(crate) fn write_stderr(message: &[u8]) {
    extern "C" {
        fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
    }
    unsafe { write(2, message.as_ptr().cast(), message.len()) };
}
