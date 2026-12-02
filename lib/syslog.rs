#![no_std]

// Syslog's connection state, kept here rather than on the Ruby module so
// it adds no Ruby-visible instance variables.

use core::cell::UnsafeCell;
use core::ffi::{c_int, CStr};
use core::sync::atomic::{AtomicBool, Ordering};
use natalie_runtime::ext::{
    box_integer_magnitude, integer_argument, integer_error, new_array, string_from_c_str, with_string_copy, CallArgs, Env, RubyResult,
    Value,
};

// The libc calls, wrapped so the identity string openlog keeps a pointer to
// lives exactly as long as the connection.
mod sys {
    use core::ffi::{c_char, c_int, c_void, CStr};

    extern "C" {
        fn openlog(ident: *const c_char, options: c_int, facility: c_int);
        fn closelog();
        fn syslog(priority: c_int, format: *const c_char, ...);
        fn setlogmask(mask: c_int) -> c_int;
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
    }

    // A NUL-terminated copy of some bytes on the C heap.
    pub(super) struct CText(*mut u8);

    impl CText {
        /// None when out of memory.
        pub(super) fn new(bytes: &[u8]) -> Option<Self> {
            // SAFETY: malloc has no preconditions.
            let copy = unsafe { malloc(bytes.len().wrapping_add(1)) }.cast::<u8>();
            if copy.is_null() {
                return None;
            }
            // SAFETY: `copy` has room for the bytes and a NUL.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
                copy.add(bytes.len()).write(0);
            }
            Some(CText(copy))
        }

        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: `new` ended the copy with a NUL.
            unsafe { CStr::from_ptr(self.0.cast()) }
        }
    }

    impl Drop for CText {
        fn drop(&mut self) {
            // SAFETY: `self.0` is this copy's own allocation.
            unsafe { free(self.0.cast()) };
        }
    }

    // The open connection; dropping it calls closelog.
    pub(super) struct Log {
        ident: CText,
    }

    impl Log {
        pub(super) fn open(ident: CText, options: c_int, facility: c_int) -> Self {
            // SAFETY: the returned Log keeps `ident` alive until closelog.
            unsafe { openlog(ident.as_c_str().as_ptr(), options, facility) };
            Log { ident }
        }

        pub(super) fn ident(&self) -> &CStr {
            self.ident.as_c_str()
        }

        pub(super) fn write(&self, priority: c_int, message: &CStr) {
            // SAFETY: "%s" takes the one NUL-terminated argument given.
            unsafe { syslog(priority, c"%s".as_ptr(), message.as_ptr()) };
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            // SAFETY: closes the connection this Log opened, before `ident` is freed.
            unsafe { closelog() };
        }
    }

    /// Sets the log mask, returning the previous one; 0 changes nothing.
    pub(super) fn set_log_mask(mask: c_int) -> c_int {
        // SAFETY: setlogmask has no preconditions.
        unsafe { setlogmask(mask) }
    }
}

use sys::{CText, Log};

struct State {
    log: Option<Log>,
    options: c_int,
    facility: c_int,
    mask: c_int,
}

const CLOSED: State = State { log: None, options: -1, facility: -1, mask: -1 };

// A spin lock around the state. Holders don't run Ruby code or allocate
// Ruby objects, so the lock is only ever held briefly or across a syslog
// write.
struct Shared {
    locked: AtomicBool,
    state: UnsafeCell<State>,
}

// SAFETY: `state` is only reached through `with_state`, which holds the lock.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared { locked: AtomicBool::new(false), state: UnsafeCell::new(CLOSED) };

fn with_state<R>(use_state: impl FnOnce(&mut State) -> R) -> R {
    while SHARED.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: this call holds the lock, so it is the state's only user.
    let result = use_state(unsafe { &mut *SHARED.state.get() });
    SHARED.locked.store(false, Ordering::Release);
    result
}

fn is_open() -> bool {
    with_state(|state| state.log.is_some())
}

fn runtime_error<T>(env: Env, message: &CStr) -> RubyResult<T> {
    integer_error(env, c"RuntimeError", message)
}

fn no_memory<T>(env: Env) -> RubyResult<T> {
    integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

fn native_int(env: Env, value: Value) -> RubyResult<c_int> {
    Ok(integer_argument(env, value)? as c_int)
}

fn int_value(number: c_int) -> RubyResult<Value> {
    box_integer_magnitude((number as i64).unsigned_abs(), number < 0)
}

fn c_copy(env: Env, string: Value) -> RubyResult<CText> {
    match with_string_copy(string, CText::new) {
        Some(text) => Ok(text),
        None => no_memory(env),
    }
}

fn syslog_open(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    if is_open() {
        return runtime_error(env, c"syslog already open");
    }
    let options = native_int(env, args.get(1))?;
    let facility = native_int(env, args.get(2))?;
    let ident = c_copy(env, args.get(0))?;
    let opened = with_state(|state| {
        if state.log.is_some() {
            return false;
        }
        state.log = Some(Log::open(ident, options, facility));
        state.options = options;
        state.facility = facility;
        state.mask = sys::set_log_mask(0);
        sys::set_log_mask(state.mask);
        true
    });
    if !opened {
        return runtime_error(env, c"syslog already open");
    }
    Ok(Value::NIL)
}

fn syslog_close(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let was_open = with_state(|state| core::mem::replace(state, CLOSED).log.is_some());
    if !was_open {
        return runtime_error(env, c"syslog not opened");
    }
    Ok(Value::NIL)
}

fn syslog_write(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    if !is_open() {
        return runtime_error(env, c"must open syslog before write");
    }
    let priority = native_int(env, args.get(0))?;
    let message = c_copy(env, args.get(1))?;
    with_state(|state| {
        if let Some(log) = &state.log {
            log.write(priority, message.as_c_str());
        }
    });
    Ok(Value::NIL)
}

fn syslog_set_mask(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    if !is_open() {
        return runtime_error(env, c"must open syslog before setting log mask");
    }
    let mask = native_int(env, args.get(0))?;
    with_state(|state| {
        state.mask = mask;
        sys::set_log_mask(mask);
    });
    Ok(Value::NIL)
}

fn syslog_state(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let snapshot = with_state(|state| {
        let log = state.log.as_ref()?;
        Some((CText::new(log.ident().to_bytes()), state.options, state.facility, state.mask))
    });
    let Some((ident, options, facility, mask)) = snapshot else {
        return Ok(Value::NIL);
    };
    let Some(ident) = ident else {
        return no_memory(env);
    };
    let values = [string_from_c_str(ident.as_c_str())?, int_value(options)?, int_value(facility)?, int_value(mask)?];
    new_array(&values)
}

natalie_runtime::rust_call!(nat_rust_syslog_open, syslog_open);
natalie_runtime::rust_call!(nat_rust_syslog_close, syslog_close);
natalie_runtime::rust_call!(nat_rust_syslog_write, syslog_write);
natalie_runtime::rust_call!(nat_rust_syslog_set_mask, syslog_set_mask);
natalie_runtime::rust_call!(nat_rust_syslog_state, syslog_state);
