// Signal.list and Signal.signame.

use crate::{
    format_start,
    hash_object::{create_hash, store_pair},
    value::{coerce_value, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_void, CStr};

// Names and numbers in MRI's listing order. The non-macOS table follows
// Linux on x86-64 and AArch64.
#[cfg(target_os = "macos")]
static SIGNALS: [(&CStr, i64); 34] = [
    (c"EXIT", 0), (c"HUP", 1), (c"INT", 2), (c"QUIT", 3), (c"ILL", 4), (c"TRAP", 5), (c"ABRT", 6),
    (c"IOT", 6), (c"EMT", 7), (c"FPE", 8), (c"KILL", 9), (c"BUS", 10), (c"SEGV", 11), (c"SYS", 12),
    (c"PIPE", 13), (c"ALRM", 14), (c"TERM", 15), (c"URG", 16), (c"STOP", 17), (c"TSTP", 18),
    (c"CONT", 19), (c"CHLD", 20), (c"CLD", 20), (c"TTIN", 21), (c"TTOU", 22), (c"IO", 23),
    (c"XCPU", 24), (c"XFSZ", 25), (c"VTALRM", 26), (c"PROF", 27), (c"WINCH", 28), (c"USR1", 30),
    (c"USR2", 31), (c"INFO", 29),
];

#[cfg(not(target_os = "macos"))]
static SIGNALS: [(&CStr, i64); 34] = [
    (c"EXIT", 0), (c"HUP", 1), (c"INT", 2), (c"QUIT", 3), (c"ILL", 4), (c"TRAP", 5), (c"ABRT", 6),
    (c"IOT", 6), (c"FPE", 8), (c"KILL", 9), (c"BUS", 7), (c"SEGV", 11), (c"SYS", 31), (c"PIPE", 13),
    (c"ALRM", 14), (c"TERM", 15), (c"URG", 23), (c"STOP", 19), (c"TSTP", 20), (c"CONT", 18),
    (c"CHLD", 17), (c"CLD", 17), (c"TTIN", 21), (c"TTOU", 22), (c"IO", 29), (c"XCPU", 24),
    (c"XFSZ", 25), (c"VTALRM", 26), (c"PROF", 27), (c"WINCH", 28), (c"USR1", 10), (c"USR2", 12),
    (c"PWR", 30), (c"POLL", 29),
];

fn signal_list(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let hash = create_hash(native_exception)?;
    let mut index: usize = 0;
    while let Some(&(name, number)) = SIGNALS.get(index) {
        let key = format_start(name, native_exception)?;
        store_pair(env, hash, key, Value::from_fixnum(number), native_exception)?;
        index = index.wrapping_add(1);
    }
    Ok(hash)
}

fn signal_name(env: *mut c_void, signal: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let number = coerce_value(env, signal, ValueConversion::Integer, native_exception)?.as_fixnum();
    let mut index: usize = 0;
    while let Some(&(name, candidate)) = SIGNALS.get(index) {
        if Some(candidate) == number {
            return format_start(name, native_exception);
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::NIL)
}

/// # Safety
///
/// The environment is live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_signal_list(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(signal_list(env, native_exception), payload) }
}

/// # Safety
///
/// The environment and signal are live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_signal_name(
    env: *mut c_void, signal: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(signal_name(env, signal, native_exception), payload) }
}

crate::rust_method::rust_method!(nat_rust_signal_list_method, |env, _, _, _, _, ne| signal_list(env, ne));
crate::rust_method::rust_method!(nat_rust_signal_signame, |env, _, args, _, _, ne| signal_name(env, args.get(0), ne));
