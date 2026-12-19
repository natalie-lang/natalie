use crate::{RubyResult, Value};
use core::ffi::c_void;

// A ThreadGroup is an object header followed by this state. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
pub(crate) struct ThreadGroupState {
    enclosed: bool,
}

fn state(group: Value) -> *mut ThreadGroupState {
    thread_group_state(group)
}

fn add(env: crate::env::EnvRef, group: Value, thread: Value) -> RubyResult<Value> {
    if crate::object::type_of(thread) != crate::object::THREAD {
        let message = crate::format_start(c"wrong argument type ")?;
        let class = crate::send_with_arguments(env, thread, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected VM/thread)")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    let _lock = crate::gc::GcLock::new();
    let old = nat_rust_thread_group_of(thread);
    if old.to_bits() == group.to_bits() {
        return Ok(group);
    }
    if !old.is_nil() && unsafe { (*state(old)).enclosed } {
        return crate::integer_methods::integer_error(env, c"ThreadError", c"can't move from the enclosed thread group");
    }
    nat_rust_thread_set_group(thread, group);
    Ok(group)
}

crate::rust_method::rust_method!(nat_rust_thread_group_add_method, |env, group, args, _, _| add(env, group, args.get(0)));
crate::rust_method::rust_method!(nat_rust_thread_group_enclose, |_, group, _, _, _| {
    unsafe { (*state(group)).enclosed = true };
    Ok(group)
});
crate::rust_method::rust_method!(nat_rust_thread_group_enclosed_p, |_, group, _, _, _| Ok(Value::from_bool(unsafe {
    (*state(group)).enclosed
})));
crate::rust_method::rust_method!(nat_rust_thread_group_list, |_, group, _, _, _| { crate::thread_object::live_threads(Some(group)) });
crate::rust_method::rust_method!(nat_rust_thread_group_method, |_, thread, _, _, _| Ok(nat_rust_thread_group_of(thread)));

#[repr(C)]
struct ThreadGroupObject {
    base: crate::object::RObject,
    state: ThreadGroupState,
}

unsafe impl crate::object::ObjectType for ThreadGroupObject {
    const TYPE: core::ffi::c_int = THREAD_GROUP;
}

const _: () = assert!(core::mem::offset_of!(ThreadGroupObject, state) == 48);
const THREAD_GROUP_SIZE: usize = core::mem::size_of::<ThreadGroupObject>();
const THREAD_GROUP: core::ffi::c_int = 36;

// ThreadGroup::Default, which the constant keeps alive.
static DEFAULT_GROUP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

// The state of a ThreadGroup; aborts for anything else.
fn thread_group_state(group: Value) -> *mut ThreadGroupState {
    let Some(object) = crate::object::Gc::<ThreadGroupObject>::from_value_of_types(group, &[THREAD_GROUP]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).state) as *mut ThreadGroupState }
}

fn allocate_thread_group(klass: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, THREAD_GROUP, THREAD_GROUP_SIZE)?;
    let group = Value::from_bits(cell as u64);
    Ok(group)
}

/// ThreadGroup.allocate.
pub(crate) fn construct_thread_group(klass: Value) -> RubyResult<Value> {
    allocate_thread_group(klass.to_bits() as *mut c_void)
}

/// Creates ThreadGroup::Default at startup.
pub(crate) fn nat_rust_create_default_thread_group(klass: Value) -> Value {
    match allocate_thread_group(klass.to_bits() as *mut c_void) {
        Ok(group) => {
            DEFAULT_GROUP.store(group.to_bits(), core::sync::atomic::Ordering::Release);
            group
        }
        Err(_) => crate::abort(),
    }
}

/// Adds a new thread to ThreadGroup::Default.
pub(crate) fn nat_rust_thread_group_add_default(env: crate::env::EnvRef, thread: Value) -> RubyResult<Value> {
    let group = Value::from_bits(DEFAULT_GROUP.load(core::sync::atomic::Ordering::Acquire));
    add(env, group, thread)
}

fn nat_rust_thread_group_of(thread: Value) -> Value {
    let group = crate::thread_object::thread_data(thread).group();
    if group.is_null() {
        Value::NIL
    } else {
        Value::from_bits(group as u64)
    }
}

fn nat_rust_thread_set_group(thread: Value, group: Value) {
    crate::thread_object::thread_data(thread).set_group(group.to_bits() as *mut c_void);
}
