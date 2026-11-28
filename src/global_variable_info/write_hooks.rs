use crate::{
    env::{current_exception, nat_rust_env_set_last_match},
    exception_object::nat_rust_exception_set_backtrace,
    read_outcome, read_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;

// Keep this in sync with WriteGlobalHook in global_variable_info.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
pub(super) enum WriteHook {
    None,
    StringOrNil,
    DeprecatedString,
    Deprecated,
    ToInteger,
    LastMatch,
    Stdout,
    Verbose,
    ExceptionBacktrace,
}

extern "C" {
}

impl WriteHook {
    pub(super) unsafe fn write(
        self, env: *mut c_void, name: *mut c_void, value: Value, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        let mut detail = 0;
        let error = || write_error(env, name, self, value, native_exception);
        match self {
            Self::None => Ok(value),
            Self::StringOrNil | Self::DeprecatedString | Self::Deprecated => {
                if value.is_nil() {
                    return Ok(value);
                }
                if !matches!(self, Self::Deprecated) && !unsafe { crate::object::is_string(value) } {
                    return error();
                }
                if !matches!(self, Self::StringOrNil) {
                    let status = unsafe {
                        nat_rust_global_warn_deprecated(env, name, native_exception, &mut detail)
                    };
                    read_outcome(status, detail)?;
                }
                Ok(value)
            }
            Self::ToInteger => {
                crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer, native_exception)
            }
            Self::LastMatch => {
                if !value.is_nil() && !unsafe { crate::object::is_match_data(value) } {
                    return error();
                }
                unsafe { nat_rust_env_set_last_match(env, value) };
                Ok(value)
            }
            Self::Stdout => {
                if crate::responds_to(env, value, c"write", native_exception)? { Ok(value) } else { error() }
            }
            Self::Verbose => {
                let verbose = value.is_truthy();
                unsafe { nat_rust_global_set_verbose(verbose) };
                Ok(if value.is_nil() { value } else { Value::from_bool(verbose) })
            }
            Self::ExceptionBacktrace => {
                let exception = unsafe { current_exception(env) };
                if exception.is_null() {
                    return error();
                }
                let status = unsafe {
                    nat_rust_exception_set_backtrace(env, exception, value, native_exception, &mut detail)
                };
                read_value_outcome(status, detail)
            }
        }
    }
}

fn write_error(env: *mut c_void, name: *mut c_void, hook: WriteHook, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    match hook {
        WriteHook::LastMatch => raise(
            env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::Inspect(crate::object::real_class(value)), Part::Text(b" (expected MatchData)")], native_exception,
        ),
        WriteHook::Stdout => raise(
            env, c"TypeError", &[Part::Text(b"$stdout must have write method, "), Part::Inspect(crate::object::real_class(value)), Part::Text(b" given")], native_exception,
        ),
        WriteHook::ExceptionBacktrace => raise(env, c"ArgumentError", &[Part::Text(b"$! not set")], native_exception),
        _ => {
            let mut length = 0;
            let bytes = unsafe { crate::symbol_object::nat_rust_symbol_bytes(name, &mut length) };
            raise(env, c"TypeError", &[Part::Text(b"value of "), Part::Bytes(bytes, length), Part::Text(b" must be String")], native_exception)
        }
    }
}

unsafe fn nat_rust_global_set_verbose(verbose: bool) {
    unsafe { (*crate::global_env::global_env_data()).verbose = verbose };
}

unsafe fn nat_rust_global_warn_deprecated(env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let outcome = crate::errors::deprecation_warn(env, &[Part::Text(b"'"), crate::symbol_object::name_part(symbol), Part::Text(b"' is deprecated")], native_exception);
    unsafe { crate::write_outcome(outcome.map(|_| 0), payload) }
}

impl WriteHook {
    // The hook with this tag (src/bootstrap.rs names them).
    pub(super) fn from_tag(tag: u8) -> Self {
        match tag {
            0 => WriteHook::None,
            1 => WriteHook::StringOrNil,
            2 => WriteHook::DeprecatedString,
            3 => WriteHook::Deprecated,
            4 => WriteHook::ToInteger,
            5 => WriteHook::LastMatch,
            6 => WriteHook::Stdout,
            7 => WriteHook::Verbose,
            8 => WriteHook::ExceptionBacktrace,
            _ => WriteHook::None,
        }
    }
}
