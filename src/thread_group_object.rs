use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{RubyResult, Status, Value};
use core::ffi::c_void;

// A ThreadGroup is an object header followed by this state. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
pub(crate) struct ThreadGroupState {
    threads: Value,
    enclosed: bool,
}


fn state(group: Value) -> *mut ThreadGroupState {
    thread_group_state(group)
}

fn threads(group: Value) -> RubyResult<Gc<ArrayObject>> {
    let state = state(group);
    if let Some(threads) = Gc::<ArrayObject>::from_value(unsafe { (*state).threads }) {
        return Ok(threads);
    }
    let (threads, array) = Gc::<ArrayObject>::create(0)?;
    unsafe { (*state).threads = array };
    Ok(threads)
}

fn add(env: *mut c_void, group: Value, thread: Value) -> RubyResult<Value> {
    if crate::object::type_of(thread) != crate::object::THREAD {
        let message = crate::format_start(c"wrong argument type ")?;
        let class = crate::send_with_arguments(env, thread, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected VM/thread)")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    let _lock = crate::gc::GcLock::new();
    let old = unsafe { nat_rust_thread_group_of(thread) };
    if old.to_bits() == group.to_bits() {
        return Ok(group);
    }
    if !old.is_nil() {
        if unsafe { (*state(old)).enclosed } {
            return crate::integer_methods::integer_error(env, c"ThreadError", c"can't move from the enclosed thread group");
        }
        let list = threads(old)?;
        let mut index = 0;
        while let Some(member) = list.get(index) {
            if member.to_bits() == thread.to_bits() {
                list.erase(index, index.wrapping_add(1));
                break;
            }
            index = index.wrapping_add(1);
        }
    }
    let list = threads(group)?;
    list.push(thread);
    unsafe { nat_rust_thread_set_group(thread, group) };
    Ok(group)
}

crate::rust_method::rust_method!(nat_rust_thread_group_add_method, |env, group, args, _, _| add(env, group, args.get(0)));
crate::rust_method::rust_method!(nat_rust_thread_group_enclose, |_, group, _, _, _| {
    unsafe { (*state(group)).enclosed = true };
    Ok(group)
});
crate::rust_method::rust_method!(nat_rust_thread_group_enclosed_p, |_, group, _, _, _| Ok(Value::from_bool(unsafe { (*state(group)).enclosed })));
crate::rust_method::rust_method!(nat_rust_thread_group_list, |_, group, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    let copy = threads(group)?.copy()?;
    Ok(copy.value())
});
crate::rust_method::rust_method!(nat_rust_thread_group_method, |_, thread, _, _, _| Ok(unsafe { nat_rust_thread_group_of(thread) }));

#[repr(C)]
struct ThreadGroupObject {
    base: crate::object::RObject,
    state: ThreadGroupState,
}

const _: () = assert!(core::mem::offset_of!(ThreadGroupObject, state) == 48);
const THREAD_GROUP_SIZE: usize = core::mem::size_of::<ThreadGroupObject>();
const THREAD_GROUP: core::ffi::c_int = 36;

// ThreadGroup::Default, which the constant keeps alive.
static mut DEFAULT_GROUP: u64 = 0;

// The state of a ThreadGroup; aborts for anything else.
fn thread_group_state(group: Value) -> *mut ThreadGroupState {
    if !crate::object::has_object_type(group, &[THREAD_GROUP]) {
        crate::abort();
    }
    (group.to_bits() as *const u8).wrapping_add(core::mem::offset_of!(ThreadGroupObject, state)) as *mut ThreadGroupState
}

fn allocate_thread_group(klass: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, THREAD_GROUP, THREAD_GROUP_SIZE)?;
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
pub(crate) unsafe extern "C" fn nat_rust_construct_thread_group(klass: Value, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_thread_group(klass.to_bits() as *mut c_void), payload) }
}

/// Creates ThreadGroup::Default at startup.
///
/// # Safety
///
/// `klass` must be the ThreadGroup class.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_create_default_thread_group(klass: Value) -> Value {
    match allocate_thread_group(klass.to_bits() as *mut c_void) {
        Ok(group) => {
            unsafe { DEFAULT_GROUP = group.to_bits() };
            group
        }
        Err(_) => crate::abort(),
    }
}

/// Adds a new thread to ThreadGroup::Default.
///
/// # Safety
///
/// The thread is live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_group_add_default(env: *mut c_void, thread: Value, payload: *mut u64) -> Status {
    let group = Value::from_bits(unsafe { DEFAULT_GROUP });
    unsafe { crate::write_value_outcome(add(env, group, thread), payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, payload: *mut u64) -> Status {
    let threads = unsafe { (*state(Value::from_bits(object as u64))).threads };
    unsafe { crate::nat_rust_visit_value(visitor, threads, payload) }
}

unsafe fn nat_rust_thread_group_of(thread: Value) -> Value {
    let group = unsafe { (*crate::thread_object::thread_data(thread)).group };
    if group.is_null() { Value::NIL } else { Value::from_bits(group as u64) }
}

unsafe fn nat_rust_thread_set_group(thread: Value, group: Value) {
    unsafe { (*crate::thread_object::thread_data(thread)).group = group.to_bits() as *mut c_void };
}
