use crate::{nat_rust_visit_value, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use alloc::boxed::Box;

use core::ffi::{c_char, c_int, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

pub(crate) struct OnceCache {
    next: *mut OnceCache,
    complete: AtomicBool,
    state: OnceState,
}

struct OnceState {
    owner: *const c_void,
    depth: usize,
    value: Option<Value>,
}

// Compiled slots and cache nodes live for the process. The native GC lock
// serializes registration, state updates, and visits.
static ROOTS: core::sync::atomic::AtomicPtr<OnceCache> = core::sync::atomic::AtomicPtr::new(null_mut());

/// # Safety
///
/// `slot` points to a writable once-cache slot that is null or holds a cache
/// from this module, and the caller holds the GC lock.
unsafe fn try_enter_once(slot: *mut *mut OnceCache, thread: *const c_void, payload: &mut u64, present: &mut bool) -> *mut OnceCache {
    let slot = unsafe { AtomicPtr::from_ptr(slot) };
    let mut cache = slot.load(Ordering::Acquire);
    if cache.is_null() {
        cache = Box::into_raw(Box::new(OnceCache {
            next: ROOTS.load(core::sync::atomic::Ordering::Acquire),
            complete: AtomicBool::new(false),
            state: OnceState { owner: null(), depth: 0, value: None },
        }));
        ROOTS.store(cache, core::sync::atomic::Ordering::Release);
        slot.store(cache, Ordering::Release);
    }
    // A waiter may have missed publication before acquiring the lock.
    if unsafe { (*cache).complete.load(Ordering::Acquire) } {
        *present = true;
        *payload = unsafe { (*cache).state.value }.unwrap_or_else(|| crate::abort()).to_bits();
        return cache;
    }
    let state = unsafe { &mut (*cache).state };
    if !state.owner.is_null() && state.owner != thread {
        return null_mut();
    }
    if let Some(value) = state.value {
        *present = true;
        *payload = value.to_bits();
        return cache;
    }
    state.owner = thread;
    state.depth = state.depth.wrapping_add(1);
    *present = false;
    *payload = Value::NIL.to_bits();
    cache
}

/// # Safety
///
/// `cache` came from a `try_enter_once` call that entered it on this thread,
/// and the caller holds the GC lock.
unsafe fn finish_once(cache: *mut OnceCache, value: Value, present: bool) {
    let state = unsafe { &mut (*cache).state };
    state.value = present.then_some(value);
    state.depth = state.depth.wrapping_sub(1);
    if state.depth == 0 {
        state.owner = null();
        // Recursive evaluations can still fail in an outer frame. Publish
        // only after the outermost evaluation succeeds.
        if present {
            unsafe { (*cache).complete.store(true, Ordering::Release) };
        }
    }
}

/// # Safety
///
/// `visitor` comes from the collector, and the caller holds the GC lock.
pub(crate) unsafe fn nat_rust_trace_once_roots(visitor: *mut c_void) {
    let mut cache = ROOTS.load(core::sync::atomic::Ordering::Acquire);
    while !cache.is_null() {
        if let Some(value) = unsafe { (*cache).state.value } {
            unsafe { nat_rust_visit_value(visitor, value) };
        }
        cache = unsafe { (*cache).next };
    }
}

pub(crate) struct OnceGuard {
    cache: *mut OnceCache,
    pub(crate) value: Option<Value>,
}

impl OnceGuard {
    /// # Safety
    ///
    /// The compiled slot and environment must remain live for the call.
    pub(crate) unsafe fn acquire(env: crate::env::EnvRef, slot: *mut *mut OnceCache) -> RubyResult<Self> {
        // Completed slots are immutable and rooted for the runtime's life.
        let cache = unsafe { AtomicPtr::from_ptr(slot) }.load(Ordering::Acquire);
        if !cache.is_null() && unsafe { (*cache).complete.load(Ordering::Acquire) } {
            return Ok(Self { cache: null_mut(), value: unsafe { (*cache).state.value } });
        }
        // Recursion follows the native thread, even across fiber switches.
        let thread = crate::thread_object::current_thread_value().to_bits() as *const c_void;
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
                crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking)?;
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

/// # Safety
///
/// `env` is live, `bytes` points to `size` readable bytes, and `slot` is a
/// writable once-cache slot that is null or holds a cache from this module.
pub(crate) unsafe fn nat_rust_cached_regexp(
    env: crate::env::EnvRef,
    bytes: *const c_char,
    size: u64,
    options: c_int,
    encoding: c_int,
    slot: *mut *mut OnceCache,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let mut guard = unsafe { OnceGuard::acquire(env, slot) }?;
        if let Some(value) = guard.value {
            return Ok(value);
        }
        *payload = Value::NIL.to_bits();
        let status = {
            crate::write_value_outcome(
                crate::regexp_object::literal_regexp(
                    env,
                    unsafe { crate::encoding::raw_slice(bytes.cast(), size as usize) },
                    options,
                    encoding,
                ),
                payload,
            )
        };
        let value = read_value_outcome(status, *payload)?;
        guard.value = Some(value);
        Ok(value)
    })();
    write_value_outcome(outcome, payload)
}
