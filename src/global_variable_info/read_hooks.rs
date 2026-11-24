use crate::{
    env::{current_exception, nat_rust_env_last_match},
    exception_object::nat_rust_exception_backtrace,
    read_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

// Keep this in sync with ReadGlobalHook in global_variable_info.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // The native bootstrap installs the hooks.
pub(super) enum ReadHook {
    None,
    ProcessId,
    LastException,
    ExceptionBacktrace,
    LastMatch,
    PreMatch,
    PostMatch,
    LastCapture,
    WholeMatch,
}

extern "C" {
    fn getpid() -> c_int;
    fn nat_rust_global_match_part(
        env: *mut c_void, matched: Value, part: ReadHook,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_global_match_count(matched: Value) -> c_int;
    fn nat_rust_global_match_group(
        matched: Value, group: c_int, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

impl ReadHook {
    pub(super) unsafe fn read(
        self, env: *mut c_void, stored: Option<Value>, native_exception: *mut c_void,
    ) -> RubyResult<Option<Value>> {
        match self {
            Self::None => Ok(stored),
            // Read the current PID on every access, including after fork.
            Self::ProcessId => Ok(Some(Value::from_fixnum(i64::from(unsafe { getpid() })))),
            Self::LastException => {
                let exception = unsafe { current_exception(env) };
                Ok(Some(if exception.is_null() { Value::NIL } else { Value::from_bits(exception as u64) }))
            }
            Self::ExceptionBacktrace => {
                let exception = unsafe { current_exception(env) };
                if exception.is_null() {
                    return Ok(None);
                }
                let mut detail = 0;
                let status = unsafe { nat_rust_exception_backtrace(exception, false, native_exception, &mut detail) };
                read_value_outcome(status, detail).map(Some)
            }
            Self::LastMatch => Ok(Some(unsafe { nat_rust_env_last_match(env, null_mut()) })),
            Self::PreMatch | Self::PostMatch | Self::LastCapture | Self::WholeMatch => {
                let matched = unsafe { nat_rust_env_last_match(env, null_mut()) };
                if matched.is_nil() {
                    return Ok(None);
                }
                if matches!(self, Self::LastCapture) {
                    return last_capture(matched, native_exception).map(Some);
                }
                let mut detail = 0;
                let status = unsafe { nat_rust_global_match_part(env, matched, self, native_exception, &mut detail) };
                read_value_outcome(status, detail).map(Some)
            }
        }
    }
}

fn last_capture(matched: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut group = unsafe { nat_rust_global_match_count(matched) };
    while group > 1 {
        group = group.wrapping_sub(1);
        let mut detail = 0;
        let status = unsafe { nat_rust_global_match_group(matched, group, native_exception, &mut detail) };
        let capture = read_value_outcome(status, detail)?;
        if !capture.is_nil() {
            return Ok(capture);
        }
    }
    Ok(Value::NIL)
}
