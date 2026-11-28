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

pub(crate) fn message(env: *mut c_void, parts: &[Part], native_exception: *mut c_void) -> RubyResult<Value> {
    let message = crate::format_start(c"", native_exception)?;
    for part in parts {
        let piece = match part {
            Part::Text(bytes) => {
                crate::string_object::string_from_bytes(bytes.as_ptr(), bytes.len(), crate::string_object::utf8_encoding(), native_exception)?
            }
            Part::CText(text) => crate::format_start(text, native_exception)?,
            Part::Bytes(bytes, length) => {
                crate::string_object::string_from_bytes(*bytes, *length, crate::string_object::utf8_encoding(), native_exception)?
            }
            Part::CPointer(text) => crate::ext::string_from_c_str(*text, native_exception)?,
            Part::Inspect(value) => send_with_arguments(env, *value, c"inspect", &[], native_exception)?,
            Part::Display(value) => send_with_arguments(env, *value, c"to_s", &[], native_exception)?,
            Part::ClassOf(value) if value.is_nil() => crate::format_start(c"nil", native_exception)?,
            Part::ClassOf(value) => class_name(env, *value, native_exception)?,
            Part::DescribeSymbol(value) if unsafe { crate::object::nat_rust_value_type(*value) } == crate::object::SYMBOL => {
                send_with_arguments(env, *value, c"inspect", &[], native_exception)?
            }
            Part::Describe(value) | Part::DescribeSymbol(value) if value.is_nil() || value.is_boolean() => {
                send_with_arguments(env, *value, c"inspect", &[], native_exception)?
            }
            Part::Describe(value) | Part::DescribeSymbol(value) => class_name(env, *value, native_exception)?,
            Part::Unsigned(number) => {
                let number = crate::integer_methods::box_integer_magnitude(*number, false, native_exception)?;
                send_with_arguments(env, number, c"to_s", &[], native_exception)?
            }
            Part::Integer(number) => send_with_arguments(env, Value::from_fixnum(*number), c"to_s", &[], native_exception)?,
        };
        send_with_arguments(env, message, c"<<", &[piece], native_exception)?;
    }
    Ok(message)
}

// The value's real class (skipping singleton classes), read directly so
// objects without a `class` method, like BasicObject, work too.
fn class_name(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    send_with_arguments(env, crate::object::real_class(value), c"inspect", &[], native_exception)
}

/// Raises a NameError for `name`.
pub(crate) fn raise_name_error<T>(env: *mut c_void, name: Value, parts: &[Part], native_exception: *mut c_void) -> RubyResult<T> {
    let message = message(env, parts, native_exception)?;
    let class = crate::top_level_constant(env, c"NameError", native_exception)?;
    let exception = send_with_arguments(env, class, c"new", &[message, name], native_exception)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }?;
    Err(RubyExit::Exception(exception.to_bits()))
}

/// Raises the exception class at `path`, a constant path from Object such
/// as `ArgumentError` or `Encoding::CompatibilityError`.
pub(crate) fn raise<T>(env: *mut c_void, path: &CStr, parts: &[Part], native_exception: *mut c_void) -> RubyResult<T> {
    let message = message(env, parts, native_exception)?;
    let object = crate::top_level_constant(env, c"Object", native_exception)?;
    let path = crate::format_start(path, native_exception)?;
    let class = send_with_arguments(env, object, c"const_get", &[path], native_exception)?;
    let exception = send_with_arguments(env, class, c"new", &[message], native_exception)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }?;
    Err(RubyExit::Exception(exception.to_bits()))
}


/// Kernel#warn's "warning: " message on $stderr.
pub(crate) fn warn(env: *mut c_void, parts: &[Part], native_exception: *mut c_void) -> RubyResult<()> {
    let text = message(env, parts, native_exception)?;
    warn_message(env, text, native_exception)
}

// Writes "file:line: warning: message" to $stderr, leaving out the location
// when the frame has none.
fn warn_message(env: *mut c_void, text: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let (file, line) = unsafe { crate::env::env_file_line(env) };
    let line_parts = [Part::CPointer(file), Part::Text(b":"), Part::Integer(line as i64), Part::Text(b": warning: "), Part::Display(text)];
    let plain_parts = [Part::Text(b"warning: "), Part::Display(text)];
    let full = message(env, if !file.is_null() && line != 0 { &line_parts } else { &plain_parts }, native_exception)?;
    let stderr = crate::read_global(env, c"$stderr", native_exception)?;
    send_with_arguments(env, stderr, c"puts", &[full], native_exception).map(|_| ())
}

/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_warn_message(env: *mut c_void, text: Value, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    unsafe { crate::write_value_outcome(warn_message(env, text, native_exception).map(|()| Value::NIL), payload) }
}

/// A warning shown only when $VERBOSE is truthy.
pub(crate) fn verbose_warn(env: *mut c_void, parts: &[Part], native_exception: *mut c_void) -> RubyResult<()> {
    if crate::read_global(env, c"$VERBOSE", native_exception)?.is_truthy() {
        warn(env, parts, native_exception)?;
    }
    Ok(())
}

/// A warning shown only when Warning[:deprecated] is truthy.
pub(crate) fn deprecation_warn(env: *mut c_void, parts: &[Part], native_exception: *mut c_void) -> RubyResult<()> {
    let warning = crate::top_level_constant(env, c"Warning", native_exception)?;
    let category = crate::value::intern_method_name(c"deprecated", native_exception)?;
    if send_with_arguments(env, warning, c"[]", &[category], native_exception)?.is_truthy() {
        warn(env, parts, native_exception)?;
    }
    Ok(())
}

// Raises SystemCallError.exception(code), which picks the Errno subclass.
pub(crate) fn raise_errno_code<T>(env: *mut c_void, code: core::ffi::c_int, native_exception: *mut c_void) -> RubyResult<T> {
    let class = crate::top_level_constant(env, c"SystemCallError", native_exception)?;
    let error = send_with_arguments(env, class, c"exception", &[Value::from_fixnum(i64::from(code))], native_exception)?;
    unsafe { crate::env::raise_prepared(env, error.to_bits(), native_exception) }?;
    Err(crate::RubyExit::Exception(error.to_bits()))
}

/// Raises the SystemCallError for `code`.
///
/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_raise_errno_code(env: *mut c_void, code: core::ffi::c_int, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    unsafe { crate::write_outcome(raise_errno_code::<u64>(env, code, native_exception), payload) }
}

/// Raises the SystemCallError for the current errno.
///
/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    let code = crate::ext::last_errno();
    unsafe { nat_rust_raise_errno_code(env, code, native_exception, payload) }
}

/// Writes raw bytes to standard error, for messages printed just before the
/// process aborts.
pub(crate) unsafe fn write_stderr(message: &[u8]) {
    extern "C" {
        fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
    }
    unsafe { write(2, message.as_ptr().cast(), message.len()) };
}
