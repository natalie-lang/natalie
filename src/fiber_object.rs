// Fiber attributes: storage and Fiber.[], the blocking flag, the
// scheduler, status, and inspect. Switching stays in fiber_object.cpp.

use crate::{
    integer_methods::integer_error,
    rust_method::rust_method,
    send_with_arguments, top_level_constant,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void, CStr};

type Ne = *mut c_void;

// Shared with the native FiberObject, which marks the storage hash.
#[repr(C)]
struct FiberAttributes {
    storage: Value,
    file: *const c_char,
    line: usize,
    blocking: bool,
}

extern "C" {
    fn nat_rust_fiber_current() -> Value;
    fn nat_rust_fiber_scheduler() -> Value;
    fn nat_rust_fiber_set_scheduler(scheduler: Value);
    fn nat_rust_env_warn_message(env: *mut c_void, message: Value, ne: Ne, payload: *mut u64) -> Status;
    fn strlen(text: *const c_char) -> usize;
}

const TERMINATED: u8 = 3;

fn attributes(fiber: Value) -> &'static mut FiberAttributes {
    unsafe { &mut *nat_rust_fiber_attributes(fiber) }
}

fn storage_of(fiber: Value) -> Value {
    let storage = attributes(fiber).storage;
    if storage.to_bits() == 0 { Value::NIL } else { storage }
}

fn current() -> Value {
    unsafe { nat_rust_fiber_current() }
}

fn raise_message<T>(env: *mut c_void, class: &CStr, message: Value, ne: Ne) -> RubyResult<T> {
    let class = top_level_constant(env, class, ne)?;
    let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }?;
    extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

fn is_a(env: *mut c_void, value: Value, class: &CStr, ne: Ne) -> RubyResult<bool> {
    let class = top_level_constant(env, class, ne)?;
    Ok(send_with_arguments(env, value, c"is_a?", &[class], ne)?.is_truthy())
}

// Fiber storage keys are Symbols; Strings convert.
fn storage_key(env: *mut c_void, key: Value, ne: Ne) -> RubyResult<Value> {
    let mut key = key;
    if unsafe { crate::object::is_string(key) } || crate::responds_to(env, key, c"to_str", ne)? {
        let string = coerce_value(env, key, ValueConversion::String, ne)?;
        key = send_with_arguments(env, string, c"to_sym", &[], ne)?;
    }
    if !is_a(env, key, c"Symbol", ne)? {
        let message = crate::format_start(c"wrong argument type ", ne)?;
        let class = send_with_arguments(env, key, c"class", &[], ne)?;
        send_with_arguments(env, message, c"<<", &[send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Symbol)", ne)?], ne)?;
        return raise_message(env, c"TypeError", message, ne);
    }
    Ok(key)
}

/// Validates a storage hash for Fiber.new and Fiber#storage=: a mutable Hash
/// with Symbol keys.
fn validate_storage(env: *mut c_void, storage: Value, ne: Ne) -> RubyResult<Value> {
    if !is_a(env, storage, c"Hash", ne)? {
        return integer_error(env, c"TypeError", c"storage must be a hash", ne);
    }
    if unsafe { crate::object::nat_rust_value_is_frozen(storage) } {
        return integer_error(env, c"FrozenError", c"storage must not be frozen", ne);
    }
    let keys = send_with_arguments(env, storage, c"keys", &[], ne)?;
    let count = crate::array_object::ArrayHandle::from_value(keys).map(|handle| handle.len()).unwrap_or(0);
    let mut index = 0;
    while index < count {
        let key = crate::array_object::ArrayHandle::from_value(keys).and_then(|handle| handle.get(index)).unwrap_or(Value::NIL);
        if !is_a(env, key, c"Symbol", ne)? {
            return integer_error(env, c"TypeError", c"wrong argument type Object (expected Symbol)", ne);
        }
        index = index.wrapping_add(1);
    }
    Ok(storage)
}

// Fiber[key] looks through the current fiber and the fibers that resumed it.
fn fiber_get(env: *mut c_void, key: Value, ne: Ne) -> RubyResult<Value> {
    let key = storage_key(env, key, ne)?;
    let mut fiber = current();
    loop {
        let storage = storage_of(fiber);
        if !storage.is_nil() && send_with_arguments(env, storage, c"key?", &[key], ne)?.is_truthy() {
            return send_with_arguments(env, storage, c"[]", &[key], ne);
        }
        let previous = unsafe { crate::fiber_object::fiber_previous(fiber) };
        if previous.is_nil() {
            return Ok(Value::NIL);
        }
        fiber = previous;
    }
}

fn fiber_set(env: *mut c_void, key: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    let key = storage_key(env, key, ne)?;
    let fiber = current();
    if storage_of(fiber).is_nil() {
        let hash = top_level_constant(env, c"Hash", ne)?;
        attributes(fiber).storage = send_with_arguments(env, hash, c"new", &[], ne)?;
    }
    let storage = storage_of(fiber);
    if value.is_nil() {
        send_with_arguments(env, storage, c"delete", &[key], ne)?;
    } else {
        send_with_arguments(env, storage, c"[]=", &[key, value], ne)?;
    }
    Ok(value)
}

fn fiber_storage(env: *mut c_void, fiber: Value, ne: Ne) -> RubyResult<Value> {
    let mut fiber_in_chain = current();
    if fiber.to_bits() != fiber_in_chain.to_bits() {
        return integer_error(env, c"ArgumentError", c"Fiber storage can only be accessed from the Fiber it belongs to", ne);
    }
    loop {
        let storage = storage_of(fiber_in_chain);
        if !storage.is_nil() {
            return Ok(storage);
        }
        let previous = unsafe { crate::fiber_object::fiber_previous(fiber_in_chain) };
        if previous.is_nil() {
            return Ok(Value::NIL);
        }
        fiber_in_chain = previous;
    }
}

fn set_storage(env: *mut c_void, fiber: Value, storage: Value, ne: Ne) -> RubyResult<Value> {
    if storage.is_nil() {
        attributes(fiber).storage = Value::from_bits(0);
        return Ok(Value::NIL);
    }
    attributes(fiber).storage = validate_storage(env, storage, ne)?;
    Ok(storage)
}

// Restores the fiber's blocking flag when Fiber.blocking's block finishes.
struct Unblock(Value);

impl Drop for Unblock {
    fn drop(&mut self) {
        attributes(self.0).blocking = false;
    }
}

fn blocking(env: *mut c_void, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fiber = current();
    let mut block = unsafe { crate::Block::new(env, block, ne) };
    if attributes(fiber).blocking {
        return block.run(&[fiber]);
    }
    attributes(fiber).blocking = true;
    let _unblock = Unblock(fiber);
    block.run(&[fiber])
}

fn set_scheduler(env: *mut c_void, scheduler: Value, ne: Ne) -> RubyResult<Value> {
    if !scheduler.is_nil() {
        let required: [(&CStr, &CStr); 4] = [
            (c"block", c"Scheduler must implement #block"),
            (c"unblock", c"Scheduler must implement #unblock"),
            (c"kernel_sleep", c"Scheduler must implement #kernel_sleep"),
            (c"io_wait", c"Scheduler must implement #io_wait"),
        ];
        let mut index = 0;
        while let Some(&(method, message)) = required.get(index) {
            if !crate::responds_to(env, scheduler, method, ne)? {
                return integer_error(env, c"ArgumentError", message, ne);
            }
            index = index.wrapping_add(1);
        }
        if !crate::responds_to(env, scheduler, c"fiber_interrupt", ne)? {
            let message = crate::format_start(c"Scheduler should implement #fiber_interrupt", ne)?;
            let mut detail = 0;
            let status = unsafe { nat_rust_env_warn_message(env, message, ne, &mut detail) };
            crate::read_outcome(status, detail)?;
        }
    }
    unsafe { nat_rust_fiber_set_scheduler(scheduler) };
    Ok(scheduler)
}

fn status_name(fiber: Value) -> &'static CStr {
    match unsafe { crate::fiber_object::fiber_status(fiber) } {
        0 => c"created",
        1 => c"resumed",
        2 => c"suspended",
        _ => c"terminated",
    }
}

// "#<Fiber:0x... file:line", shared by inspect and hash.
fn description(env: *mut c_void, fiber: Value, ne: Ne) -> RubyResult<Value> {
    let output = crate::format_start(c"#<", ne)?;
    let push = |part: Value| send_with_arguments(env, output, c"<<", &[part], ne).map(|_| ());
    let class = send_with_arguments(env, fiber, c"class", &[], ne)?;
    push(send_with_arguments(env, class, c"inspect", &[], ne)?)?;
    push(crate::format_start(c":0x", ne)?)?;
    let id = send_with_arguments(env, fiber, c"object_id", &[], ne)?;
    push(send_with_arguments(env, id, c"to_s", &[Value::from_fixnum(16)], ne)?)?;
    let state = attributes(fiber);
    if !state.file.is_null() && state.line != 0 {
        let (file, line) = (state.file, state.line);
        push(crate::format_start(c" ", ne)?)?;
        let name = crate::string_object::string_from_bytes(
            file.cast(),
            unsafe { strlen(file) },
            crate::string_object::utf8_encoding(),
            ne,
        )?;
        push(name)?;
        push(crate::format_start(c":", ne)?)?;
        push(send_with_arguments(env, Value::from_fixnum(line as i64), c"to_s", &[], ne)?)?;
    }
    Ok(output)
}

fn fiber_inspect(env: *mut c_void, fiber: Value, ne: Ne) -> RubyResult<Value> {
    let output = description(env, fiber, ne)?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(c" (", ne)?], ne)?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(status_name(fiber), ne)?], ne)?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(c")>", ne)?], ne)?;
    Ok(output)
}

rust_method!(nat_rust_fiber_get, |env, _, args, _, _, ne| fiber_get(env, args.get(0), ne));
rust_method!(nat_rust_fiber_set, |env, _, args, _, _, ne| fiber_set(env, args.get(0), args.get(1), ne));
rust_method!(nat_rust_fiber_blocking, |env, _, _, _, block, ne| blocking(env, block, ne));
rust_method!(nat_rust_fiber_blocking_current_p, |_, _, _, _, _, _| {
    Ok(if attributes(current()).blocking { Value::from_fixnum(1) } else { Value::from_bool(false) })
});
rust_method!(nat_rust_fiber_current_method, |_, _, _, _, _, _| Ok(current()));
rust_method!(nat_rust_fiber_scheduler_method, |_, _, _, _, _, _| Ok(unsafe { nat_rust_fiber_scheduler() }));
rust_method!(nat_rust_fiber_set_scheduler_method, |env, _, args, _, _, ne| set_scheduler(env, args.get(0), ne));
rust_method!(nat_rust_fiber_alive_p, |_, fiber, _, _, _, _| Ok(Value::from_bool(unsafe { crate::fiber_object::fiber_status(fiber) } != TERMINATED)));
rust_method!(nat_rust_fiber_blocking_p, |_, fiber, _, _, _, _| Ok(Value::from_bool(attributes(fiber).blocking)));
rust_method!(nat_rust_fiber_hash, |env, fiber, _, _, _, ne| {
    let text = description(env, fiber, ne)?;
    send_with_arguments(env, text, c"hash", &[], ne)
});
rust_method!(nat_rust_fiber_status_method, |_, fiber, _, _, _, ne| crate::value::intern_method_name(status_name(fiber), ne));
rust_method!(nat_rust_fiber_storage, |env, fiber, _, _, _, ne| fiber_storage(env, fiber, ne));
rust_method!(nat_rust_fiber_set_storage, |env, fiber, args, _, _, ne| set_storage(env, fiber, args.get(0), ne));
rust_method!(nat_rust_fiber_inspect, |env, fiber, _, _, _, ne| fiber_inspect(env, fiber, ne));

/// Validates Fiber.new's storage: keyword for the native initializer.
///
/// # Safety
///
/// The environment and value are live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_fiber_validate_storage(
    env: *mut c_void, storage: Value, ne: Ne, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(validate_storage(env, storage, ne), payload) }
}

// object_layout.cpp checks this offset.
pub(crate) unsafe fn fiber_previous(fiber: Value) -> Value {
    unsafe { let previous = *((fiber.to_bits() as *const u8).wrapping_add(FIBER_PREVIOUS_OFFSET) as *const u64); if previous == 0 { Value::NIL } else { Value::from_bits(previous) } }
}

// object_layout.cpp checks this offset.
pub(crate) unsafe fn fiber_status(fiber: Value) -> u8 {
    unsafe { *((fiber.to_bits() as *const u8).wrapping_add(FIBER_STATUS_OFFSET) as *const u32) as u8 }
}

// Offsets into a fiber's fields (`FiberObject::Data`, after the 48-byte
// object header); object_layout.cpp checks them.
const FIBER_STATUS_OFFSET: usize = 176;
const FIBER_PREVIOUS_OFFSET: usize = 208;
const FIBER_ATTRIBUTES_OFFSET: usize = 80;

unsafe fn nat_rust_fiber_attributes(fiber: Value) -> *mut FiberAttributes {
    (fiber.to_bits() as *mut u8).wrapping_add(FIBER_ATTRIBUTES_OFFSET).cast()
}

// object_layout.cpp checks this offset.
const MODULE_EVAL_SCOPE_OFFSET: usize = 224;

/// The current fiber's innermost module_eval scope slot.
///
/// # Safety
///
/// Threads must be set up.
pub(crate) unsafe fn module_eval_slot() -> *mut *mut crate::module_object::ModuleEvalScope {
    crate::thread_object::current_fiber().cast::<u8>().wrapping_add(MODULE_EVAL_SCOPE_OFFSET).cast()
}

const INSTANCE_EVAL_SCOPE_OFFSET: usize = 232;
const MISSING_DISPATCH_OFFSET: usize = 240;

/// The current fiber's innermost instance_eval scope slot.
///
/// # Safety
///
/// Threads must be set up.
pub(crate) unsafe fn instance_eval_slot() -> *mut *mut crate::object::InstanceEvalScope {
    crate::thread_object::current_fiber().cast::<u8>().wrapping_add(INSTANCE_EVAL_SCOPE_OFFSET).cast()
}

/// The current fiber's method_missing dispatch slot, or null before threads
/// are set up.
pub(crate) fn missing_dispatch_slot() -> *mut *mut crate::value::MissingDispatch {
    let fiber = crate::thread_object::current_fiber();
    if fiber.is_null() {
        return core::ptr::null_mut();
    }
    fiber.cast::<u8>().wrapping_add(MISSING_DISPATCH_OFFSET).cast()
}

const MATCH_SCOPES_OFFSET: usize = 248;

/// The current fiber's foreign match scopes, or null before threads are set
/// up.
pub(crate) fn current_match_scopes() -> *mut c_void {
    let fiber = crate::thread_object::current_fiber();
    if fiber.is_null() {
        return core::ptr::null_mut();
    }
    fiber.cast::<u8>().wrapping_add(MATCH_SCOPES_OFFSET).cast()
}
