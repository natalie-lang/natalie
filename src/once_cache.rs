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

unsafe fn try_enter_once(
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

unsafe fn finish_once(cache: *mut OnceCache, value: Value, present: bool) {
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
        // Recursion follows the native thread, even across fiber switches.
        let thread = unsafe { crate::thread_object::nat_rust_thread_current() }.to_bits() as *const c_void;
        let mut present = false;
        let mut value = 0;
        let try_enter = |present: &mut bool, value: &mut u64| {
            let _lock = crate::gc::GcLock::new();
            unsafe { try_enter_once(slot, thread, value, present) }
        };
        let mut cache = try_enter(&mut present, &mut value);
        if cache.is_null() {
            // Another thread is evaluating it: wait, staying interruptible.
            let _sleeping = crate::thread_object::Sleeping::start();
            while cache.is_null() {
                let mut detail = 0;
                let status = unsafe { crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking, native_exception, &mut detail) };
                read_outcome(status, detail)?;
                crate::thread_object::pause_briefly();
                cache = try_enter(&mut present, &mut value);
            }
        }
        let cache = if present { null_mut() } else { cache };
        Ok(Self { cache, value: present.then_some(Value::from_bits(value)) })
    }
}

impl Drop for OnceGuard {
    fn drop(&mut self) {
        if self.cache.is_null() {
            return;
        }
        // A failed outer evaluation discards even a value produced by an
        // inner recursive evaluation.
        let _lock = crate::gc::GcLock::new();
        unsafe { finish_once(self.cache, self.value.unwrap_or(Value::NIL), self.value.is_some()) };
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cached_regexp(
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
            crate::write_value_outcome(crate::regexp_object::literal_regexp(env, bytes, size, options, encoding, native_exception), payload)
        };
        let value = read_value_outcome(status, unsafe { *payload })?;
        guard.value = Some(value);
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
