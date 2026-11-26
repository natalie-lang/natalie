use crate::{RubyResult, Status, Value};
use core::ffi::c_void;

// Shared with ThreadGroupObject in thread_group_object.hpp.
#[repr(C)]
pub(crate) struct ThreadGroupState {
    threads: Value,
    enclosed: bool,
}

extern "C" {
    fn nat_rust_thread_group_of(thread: Value) -> Value;
    fn nat_rust_thread_set_group(thread: Value, group: Value);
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

/// # Safety
///
/// The group and thread are live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_group_add(
    env: *mut c_void, group: Value, thread: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(add(env, group, thread, native_exception), payload) }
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

// object_layout.cpp checks this offset.
unsafe fn thread_group_state(group: Value) -> *mut ThreadGroupState {
    (group.to_bits() as *const u8).wrapping_add(48) as *mut ThreadGroupState
}
