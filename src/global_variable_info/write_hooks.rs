use crate::{env::current_exception, exception_object::nat_rust_exception_set_backtrace, read_value_outcome, RubyResult, Value};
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

impl WriteHook {
    pub(super) fn write(self, env: crate::env::EnvRef, name: *mut c_void, value: Value) -> RubyResult<Value> {
        let mut detail = 0;
        let error = || write_error(env, name, self, value);
        match self {
            Self::None => Ok(value),
            Self::StringOrNil | Self::DeprecatedString | Self::Deprecated => {
                if value.is_nil() {
                    return Ok(value);
                }
                if !matches!(self, Self::Deprecated) && !crate::object::is_string(value) {
                    return error();
                }
                if !matches!(self, Self::StringOrNil) {
                    nat_rust_global_warn_deprecated(env, name)?;
                }
                Ok(value)
            }
            Self::ToInteger => crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer),
            Self::LastMatch => {
                if !value.is_nil() && !crate::object::is_match_data(value) {
                    return error();
                }
                crate::env::set_last_match(env, value);
                Ok(value)
            }
            Self::Stdout => {
                if crate::responds_to(env, value, c"write")? {
                    Ok(value)
                } else {
                    error()
                }
            }
            Self::Verbose => {
                let verbose = value.is_truthy();
                nat_rust_global_set_verbose(verbose);
                Ok(if value.is_nil() { value } else { Value::from_bool(verbose) })
            }
            Self::ExceptionBacktrace => {
                let exception = current_exception(env);
                if exception.is_null() {
                    return error();
                }
                // SAFETY: `exception` is the current frame's non-null exception.
                let status = unsafe { nat_rust_exception_set_backtrace(env, exception, value, &mut detail) };
                read_value_outcome(status, detail)
            }
        }
    }
}

fn write_error(env: crate::env::EnvRef, name: *mut c_void, hook: WriteHook, value: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    match hook {
        WriteHook::LastMatch => raise(
            env,
            c"TypeError",
            &[Part::Text(b"wrong argument type "), Part::Inspect(crate::object::real_class(value)), Part::Text(b" (expected MatchData)")],
        ),
        WriteHook::Stdout => raise(
            env,
            c"TypeError",
            &[Part::Text(b"$stdout must have write method, "), Part::Inspect(crate::object::real_class(value)), Part::Text(b" given")],
        ),
        WriteHook::ExceptionBacktrace => raise(env, c"ArgumentError", &[Part::Text(b"$! not set")]),
        _ => raise(
            env,
            c"TypeError",
            &[
                Part::Text(b"value of "),
                Part::Text(crate::symbol_object::SymbolRef::expect_ptr(name).name()),
                Part::Text(b" must be String"),
            ],
        ),
    }
}

fn nat_rust_global_set_verbose(verbose: bool) {
    crate::global_env::global_env().set_verbose(verbose);
}

fn nat_rust_global_warn_deprecated(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<u64> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let outcome =
        crate::errors::deprecation_warn(env, &[Part::Text(b"'"), crate::symbol_object::name_part(symbol), Part::Text(b"' is deprecated")]);
    outcome.map(|_| 0)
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
