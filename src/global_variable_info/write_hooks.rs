use crate::{
    env::{current_exception, nat_rust_env_set_last_match},
    exception_object::nat_rust_exception_set_backtrace,
    read_outcome, read_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;

// Keep this in sync with WriteGlobalHook in global_variable_info.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // The native bootstrap installs the hooks.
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
    fn nat_rust_value_is_string(value: Value) -> bool;
    fn nat_rust_global_is_match_data(value: Value) -> bool;
    fn nat_rust_global_set_verbose(verbose: bool);
    fn nat_rust_global_warn_deprecated(
        env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_global_to_integer(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_global_responds_to_write(
        env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_global_write_error(
        env: *mut c_void, name: *mut c_void, hook: WriteHook, value: Value,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

impl WriteHook {
    pub(super) unsafe fn write(
        self, env: *mut c_void, name: *mut c_void, value: Value, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        let mut detail = 0;
        let error = || {
            let mut detail = 0;
            let status = unsafe {
                nat_rust_global_write_error(env, name, self, value, native_exception, &mut detail)
            };
            read_value_outcome(status, detail)
        };
        match self {
            Self::None => Ok(value),
            Self::StringOrNil | Self::DeprecatedString | Self::Deprecated => {
                if value.is_nil() {
                    return Ok(value);
                }
                if !matches!(self, Self::Deprecated) && !unsafe { nat_rust_value_is_string(value) } {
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
                let status = unsafe {
                    nat_rust_global_to_integer(env, value, native_exception, &mut detail)
                };
                read_value_outcome(status, detail)
            }
            Self::LastMatch => {
                if !value.is_nil() && !unsafe { nat_rust_global_is_match_data(value) } {
                    return error();
                }
                unsafe { nat_rust_env_set_last_match(env, value) };
                Ok(value)
            }
            Self::Stdout => {
                let status = unsafe {
                    nat_rust_global_responds_to_write(env, value, native_exception, &mut detail)
                };
                if read_value_outcome(status, detail)?.is_truthy() { Ok(value) } else { error() }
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
