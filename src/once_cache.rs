use crate::{
    instance_variables::allocate, nat_rust_visit_value, read_outcome, read_value_outcome,
    write_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{addr_of_mut, null, null_mut};

pub(crate) struct OnceCache {
    next: *mut OnceCache,
    owner: *const c_void,
    depth: usize,
    value: Option<Value>,
}

// Compiled slots and cache nodes live for the process. The native GC lock
// serializes registration, state updates, and visits.
static mut ROOTS: *mut OnceCache = null_mut();

extern "C" {
    fn nat_rust_acquire_once(
        env: *mut c_void, slot: *mut *mut c_void, acquired: *mut *mut c_void, present: *mut bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_release_once(cache: *mut c_void, value: Value, present: bool);
    fn nat_rust_create_literal_regexp(
        env: *mut c_void, bytes: *const c_char, size: u64, options: c_int, encoding: c_int,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

#[no_mangle]
unsafe extern "C" fn nat_rust_try_enter_once_locked(
    slot: *mut *mut OnceCache, thread: *const c_void, payload: *mut u64, present: *mut bool,
) -> *mut OnceCache {
    let mut cache = unsafe { *slot };
    if cache.is_null() {
        let roots = addr_of_mut!(ROOTS);
        cache = allocate(OnceCache { next: unsafe { *roots }, owner: null(), depth: 0, value: None });
        unsafe {
            *roots = cache;
            *slot = cache;
        }
    }
    let state = unsafe { &mut *cache };
    if !state.owner.is_null() && state.owner != thread {
        return null_mut();
    }
    if let Some(value) = state.value {
        unsafe {
            *present = true;
            *payload = value.to_bits();
        }
        return cache;
    }
    state.owner = thread;
    state.depth = state.depth.wrapping_add(1);
    unsafe {
        *present = false;
        *payload = Value::NIL.to_bits();
    }
    cache
}

#[no_mangle]
unsafe extern "C" fn nat_rust_finish_once_locked(cache: *mut OnceCache, value: Value, present: bool) {
    let state = unsafe { &mut *cache };
    state.value = present.then_some(value);
    state.depth = state.depth.wrapping_sub(1);
    if state.depth == 0 {
        state.owner = null();
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_once_roots(
    visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut cache = unsafe { *addr_of_mut!(ROOTS) };
        while !cache.is_null() {
            if let Some(value) = unsafe { (*cache).value } {
                let mut detail = 0;
                let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
            cache = unsafe { (*cache).next };
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

pub(crate) struct OnceGuard {
    cache: *mut OnceCache,
    pub(crate) value: Option<Value>,
}

impl OnceGuard {
    // The compiled slot and environment must remain live for the call.
    pub(crate) unsafe fn acquire(
        env: *mut c_void, slot: *mut *mut OnceCache, native_exception: *mut c_void,
    ) -> RubyResult<Self> {
        let mut cache = null_mut();
        let mut present = false;
        let mut detail = 0;
        let status = unsafe {
            nat_rust_acquire_once(env, slot.cast(), &mut cache, &mut present, native_exception, &mut detail)
        };
        let value = read_value_outcome(status, detail)?;
        let cache = if present { null_mut() } else { cache.cast() };
        Ok(Self { cache, value: present.then_some(value) })
    }
}

impl Drop for OnceGuard {
    fn drop(&mut self) {
        if self.cache.is_null() {
            return;
        }
        // A failed outer evaluation discards even a value produced by an
        // inner recursive evaluation.
        unsafe { nat_rust_release_once(self.cache.cast(), self.value.unwrap_or(Value::NIL), self.value.is_some()) };
    }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_cached_regexp(
    env: *mut c_void, bytes: *const c_char, size: u64, options: c_int, encoding: c_int,
    slot: *mut *mut OnceCache, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut guard = unsafe { OnceGuard::acquire(env, slot, native_exception) }?;
        if let Some(value) = guard.value {
            return Ok(value);
        }
        unsafe { payload.write(Value::NIL.to_bits()) };
        let status = unsafe {
            nat_rust_create_literal_regexp(env, bytes, size, options, encoding, native_exception, payload)
        };
        let value = read_value_outcome(status, unsafe { *payload })?;
        guard.value = Some(value);
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
