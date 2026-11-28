use crate::{
    env::{current_exception, nat_rust_env_last_match},
    exception_object::nat_rust_exception_backtrace,
    read_value_outcome, RubyResult, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

// Keep this in sync with ReadGlobalHook in global_variable_info.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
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
                let pointer = matched.to_bits() as *const c_void;
                match self {
                    Self::PreMatch => crate::match_data_object::surrounding_capture(pointer, false, native_exception).map(Some),
                    Self::PostMatch => crate::match_data_object::surrounding_capture(pointer, true, native_exception).map(Some),
                    _ => crate::match_data_object::match_group(matched, 0, native_exception).map(Some),
                }
            }
        }
    }
}

fn last_capture(matched: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut group = crate::match_data_object::match_group_count(matched);
    while group > 1 {
        group = group.wrapping_sub(1);
        let capture = crate::match_data_object::match_group(matched, group as i64, native_exception)?;
        if !capture.is_nil() {
            return Ok(capture);
        }
    }
    Ok(Value::NIL)
}

impl ReadHook {
    // The hook with this tag (src/bootstrap.rs names them).
    pub(super) fn from_tag(tag: u8) -> Self {
        match tag {
            0 => ReadHook::None,
            1 => ReadHook::ProcessId,
            2 => ReadHook::LastException,
            3 => ReadHook::ExceptionBacktrace,
            4 => ReadHook::LastMatch,
            5 => ReadHook::PreMatch,
            6 => ReadHook::PostMatch,
            7 => ReadHook::LastCapture,
            8 => ReadHook::WholeMatch,
            _ => ReadHook::None,
        }
    }
}
