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
crate::rust_method::rust_method!(nat_rust_thread_group_list, |_, group, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    let copy = threads(group)?.copy()?;
    Ok(copy.value())
});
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
    unsafe { (*state(group)).threads = Value::NIL };
    Ok(group)
}

/// ThreadGroup.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_construct_thread_group(klass: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(allocate_thread_group(klass.to_bits() as *mut c_void), payload)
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

/// # Safety
///
/// `object` is a live ThreadGroup cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let threads = unsafe { (*state(Value::from_bits(object as u64))).threads };
    unsafe { crate::nat_rust_visit_value(visitor, threads) }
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
