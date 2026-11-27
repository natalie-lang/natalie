use crate::{RubyResult, Status, Value};
use core::ffi::c_void;

// A ThreadGroup is an object header followed by this state. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
pub(crate) struct ThreadGroupState {
    threads: Value,
    enclosed: bool,
}

extern "C" {
}

fn state(group: Value) -> *mut ThreadGroupState {
    unsafe { thread_group_state(group) }
}

fn threads(group: Value, ne: *mut c_void) -> RubyResult<crate::array_object::ArrayHandle> {
    let state = state(group);
    if unsafe { (*state).threads.is_nil() } {
        let (_, array) = crate::array_object::ArrayHandle::create(0, ne)?;
        unsafe { (*state).threads = array };
    }
    Ok(crate::array_object::ArrayHandle::from_value(unsafe { (*state).threads }).unwrap_or(crate::array_object::ArrayHandle::null()))
}

fn add(env: *mut c_void, group: Value, thread: Value, ne: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::nat_rust_value_type(thread) } != crate::object::THREAD {
        let message = crate::format_start(c"wrong argument type ", ne)?;
        let class = crate::send_with_arguments(env, thread, c"class", &[], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected VM/thread)", ne)?], ne)?;
        let error = crate::top_level_constant(env, c"TypeError", ne)?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    let _lock = crate::gc::GcLock::new();
    let old = unsafe { nat_rust_thread_group_of(thread) };
    if old.to_bits() == group.to_bits() {
        return Ok(group);
    }
    if !old.is_nil() {
        if unsafe { (*state(old)).enclosed } {
            return crate::integer_methods::integer_error(env, c"ThreadError", c"can't move from the enclosed thread group", ne);
        }
        let list = threads(old, ne)?;
        let mut index = 0;
        while let Some(member) = list.get(index) {
            if member.to_bits() == thread.to_bits() {
                unsafe { crate::array_storage::nat_rust_array_storage_erase(list.storage, index, index.wrapping_add(1)) };
                break;
            }
            index = index.wrapping_add(1);
        }
    }
    let list = threads(group, ne)?;
    unsafe { list.push_locked(thread) };
    unsafe { nat_rust_thread_set_group(thread, group) };
    Ok(group)
}

crate::rust_method::rust_method!(nat_rust_thread_group_add_method, |env, group, args, _, _, ne| add(env, group, args.get(0), ne));
crate::rust_method::rust_method!(nat_rust_thread_group_enclose, |_, group, _, _, _, _| {
    unsafe { (*state(group)).enclosed = true };
    Ok(group)
});
crate::rust_method::rust_method!(nat_rust_thread_group_enclosed_p, |_, group, _, _, _, _| Ok(Value::from_bool(unsafe { (*state(group)).enclosed })));
crate::rust_method::rust_method!(nat_rust_thread_group_list, |_, group, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    let copy = threads(group, ne)?.copy(ne)?;
    Ok(Value::from_bits(copy.owner as u64))
});
crate::rust_method::rust_method!(nat_rust_thread_group_method, |_, thread, _, _, _, _| Ok(unsafe { nat_rust_thread_group_of(thread) }));

const THREAD_GROUP_STATE_OFFSET: usize = 48;
const THREAD_GROUP_SIZE: usize = THREAD_GROUP_STATE_OFFSET + core::mem::size_of::<ThreadGroupState>();
const THREAD_GROUP: core::ffi::c_int = 36;

// ThreadGroup::Default, which the constant keeps alive.
static mut DEFAULT_GROUP: u64 = 0;

unsafe fn thread_group_state(group: Value) -> *mut ThreadGroupState {
    (group.to_bits() as *const u8).wrapping_add(THREAD_GROUP_STATE_OFFSET) as *mut ThreadGroupState
}

fn allocate_thread_group(klass: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, THREAD_GROUP, THREAD_GROUP_SIZE, ne)?;
    let group = Value::from_bits(cell as u64);
    unsafe { (*state(group)).threads = Value::NIL };
    Ok(group)
}

/// ThreadGroup.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_thread_group(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_thread_group(klass.to_bits() as *mut c_void, native_exception), payload) }
}

/// Creates ThreadGroup::Default at startup.
///
/// # Safety
///
/// `klass` must be the ThreadGroup class.
#[no_mangle]
unsafe extern "C" fn nat_rust_create_default_thread_group(klass: Value) -> Value {
    extern "C" {
        fn abort() -> !;
    }
    match allocate_thread_group(klass.to_bits() as *mut c_void, core::ptr::null_mut()) {
        Ok(group) => {
            unsafe { DEFAULT_GROUP = group.to_bits() };
            group
        }
        Err(_) => unsafe { abort() },
    }
}

/// Adds a new thread to ThreadGroup::Default.
///
/// # Safety
///
/// The thread is live and both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_thread_group_add_default(env: *mut c_void, thread: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let group = Value::from_bits(unsafe { DEFAULT_GROUP });
    unsafe { crate::write_value_outcome(add(env, group, thread, native_exception), payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let threads = unsafe { (*state(Value::from_bits(object as u64))).threads };
    unsafe { crate::nat_rust_visit_value(visitor, threads, native_exception, payload) }
}

unsafe fn nat_rust_thread_group_of(thread: Value) -> Value {
    let group = unsafe { (*crate::thread_object::thread_data(thread)).group };
    if group.is_null() { Value::NIL } else { Value::from_bits(group as u64) }
}

unsafe fn nat_rust_thread_set_group(thread: Value, group: Value) {
    unsafe { (*crate::thread_object::thread_data(thread)).group = group.to_bits() as *mut c_void };
}
