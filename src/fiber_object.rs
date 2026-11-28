// Fibers: creating and switching between coroutines, storage and Fiber.[],
// the blocking flag, the scheduler, status, and inspect. minicoro and the
// sanitizer hooks are reached through fiber_switch.c.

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
    crate::thread_object::current_fiber_value()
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
    unsafe { (*crate::thread_object::thread_data(crate::thread_object::current_thread_value())).fiber_scheduler = scheduler };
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
rust_method!(nat_rust_fiber_scheduler_method, |_, _, _, _, _, _| Ok(nat_rust_fiber_scheduler()));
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

use crate::array_storage::ArrayStorage;

/// A fiber's fields after the object header, mirroring `FiberObject::Data`.
/// object_layout.cpp checks the layout.
#[repr(C)]
pub(crate) struct FiberData {
    args_stack: ArrayStorage,
    block: *mut c_void,
    attributes: FiberAttributes,
    coroutine: *mut c_void,
    start_of_stack: *mut c_void,
    end_of_stack: *mut c_void,
    thread: *mut c_void,
    thread_storage: *mut c_void,
    asan_fake_stack_start: *mut c_void,
    asan_stack_base: *mut c_void,
    asan_stack_size: usize,
    status: u32,
    args: ArrayStorage,
    previous_fiber: *mut c_void,
    recursion: *mut c_void,
    module_eval_scope: *mut c_void,
    instance_eval_scope: *mut c_void,
    missing_dispatch: *mut c_void,
    match_scopes: [u64; 2],
    error: *mut c_void,
    redo_flag: bool,
}

const FIBER_DATA_OFFSET: usize = 48;
const _: () = assert!(
    core::mem::size_of::<FiberData>() == 232
        && FIBER_DATA_OFFSET + core::mem::offset_of!(FiberData, attributes) == FIBER_ATTRIBUTES_OFFSET
        && FIBER_DATA_OFFSET + core::mem::offset_of!(FiberData, status) == FIBER_STATUS_OFFSET
        && FIBER_DATA_OFFSET + core::mem::offset_of!(FiberData, previous_fiber) == FIBER_PREVIOUS_OFFSET
        && FIBER_DATA_OFFSET + core::mem::offset_of!(FiberData, module_eval_scope) == MODULE_EVAL_SCOPE_OFFSET
        && FIBER_DATA_OFFSET + core::mem::offset_of!(FiberData, match_scopes) == MATCH_SCOPES_OFFSET
);

const RESUMED: u32 = 1;
const SUSPENDED: u32 = 2;
const STACK_SIZE: usize = 1024 * 1024;
const MCO_SUCCESS: core::ffi::c_int = 0;

extern "C" {
    fn nat_fiber_coroutine_create(
        entry: unsafe extern "C" fn(*mut c_void), user_data: *mut c_void, stack_size: usize, stack_start: *mut *mut c_void,
    ) -> *mut c_void;
    fn nat_fiber_coroutine_user_data(coroutine: *mut c_void) -> *mut c_void;
    fn mco_resume(coroutine: *mut c_void) -> core::ffi::c_int;
    fn mco_yield(coroutine: *mut c_void) -> core::ffi::c_int;
    fn mco_running() -> *mut c_void;
    fn nat_fiber_start_switch(fake_stack_save: *mut *mut c_void, bottom: *const c_void, size: usize);
    fn nat_fiber_finish_switch(fake_stack: *mut c_void, bottom_old: *mut *mut c_void, size_old: *mut usize);
    fn nat_fiber_current_fake_stack() -> *mut c_void;
    fn nat_fiber_sanitized() -> core::ffi::c_int;
    fn nat_rust_set_current_arg_stack(stack: *mut ArrayStorage);
    fn nat_rust_thread_current() -> Value;
    fn abort() -> !;
    fn mco_destroy(coroutine: *mut c_void) -> core::ffi::c_int;
    fn nat_gc_scan_memory(visitor: *mut c_void, start: *const c_void, end: *const c_void, fake_stack: *mut c_void);
}

const FIBER: core::ffi::c_int = 14;
const FIBER_SIZE: usize = FIBER_DATA_OFFSET + core::mem::size_of::<FiberData>();
const STATUS_TERMINATED: u32 = 3;

/// A new fiber of class `klass`, not yet started.
pub(crate) fn create_fiber(klass: *mut c_void, ne: Ne) -> RubyResult<*mut c_void> {
    let cell = crate::object::allocate_object(klass, FIBER, FIBER_SIZE, ne)?.cast::<c_void>();
    unsafe {
        cell.cast::<u8>().wrapping_add(FIBER_DATA_OFFSET).cast::<FiberData>().write(FiberData {
            args_stack: ArrayStorage::empty(),
            block: core::ptr::null_mut(),
            attributes: FiberAttributes { storage: Value::from_bits(0), file: core::ptr::null(), line: 0, blocking: false },
            coroutine: core::ptr::null_mut(),
            start_of_stack: core::ptr::null_mut(),
            end_of_stack: core::ptr::null_mut(),
            thread: core::ptr::null_mut(),
            thread_storage: core::ptr::null_mut(),
            asan_fake_stack_start: core::ptr::null_mut(),
            asan_stack_base: core::ptr::null_mut(),
            asan_stack_size: 0,
            status: 0,
            args: ArrayStorage::empty(),
            previous_fiber: core::ptr::null_mut(),
            recursion: core::ptr::null_mut(),
            module_eval_scope: core::ptr::null_mut(),
            instance_eval_scope: core::ptr::null_mut(),
            missing_dispatch: core::ptr::null_mut(),
            match_scopes: [0; 2],
            error: core::ptr::null_mut(),
            redo_flag: false,
        });
    }
    Ok(cell)
}

/// Fiber.allocate.
///
/// # Safety
///
/// `klass` is a live class and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_construct_fiber(klass: Value, ne: Ne, payload: *mut u64) -> Status {
    let outcome = create_fiber(klass.to_bits() as *mut c_void, ne).map(|fiber| Value::from_bits(fiber as u64));
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// A thread's main fiber, which runs on the thread's own stack from
/// `start_of_stack`. Startup and new threads call this.
///
/// # Safety
///
/// `thread` is a live Thread.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_create_main_fiber(thread: *mut c_void, start_of_stack: *mut c_void) -> *mut c_void {
    let mut native_exception = 0u64;
    let ne = core::ptr::addr_of_mut!(native_exception).cast();
    let klass = crate::top_level_constant(core::ptr::null_mut(), c"Fiber", ne).map(|class| class.to_bits() as *mut c_void);
    let Ok(fiber) = klass.and_then(|klass| create_fiber(klass, ne)) else {
        unsafe { crate::errors::write_stderr(b"[FATAL] could not create a main fiber\n") };
        unsafe { abort() };
    };
    unsafe { nat_rust_attach_main_fiber(fiber, thread, start_of_stack) };
    fiber
}

/// Binds an existing main fiber to `thread`'s stack and makes its argument
/// stack current.
///
/// # Safety
///
/// `fiber` and `thread` are live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_attach_main_fiber(fiber: *mut c_void, thread: *mut c_void, start_of_stack: *mut c_void) {
    let fields = data(fiber);
    fields.start_of_stack = start_of_stack;
    fields.thread = thread;
    fields.asan_fake_stack_start = unsafe { nat_fiber_current_fake_stack() };
    unsafe { nat_rust_set_current_arg_stack(&mut fields.args_stack) };
}

/// The ASan fake stack of the fiber, or null.
///
/// # Safety
///
/// `fiber` is null or a live Fiber.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_fiber_fake_stack(fiber: *mut c_void) -> *mut c_void {
    if fiber.is_null() { core::ptr::null_mut() } else { data(fiber).asan_fake_stack_start }
}

/// Marks what a fiber references, including its suspended stack.
///
/// # Safety
///
/// `fiber` is a live Fiber and `visitor` comes from the collector.
pub(crate) unsafe fn trace_fiber(fiber: *mut c_void, visitor: *mut c_void, ne: Ne, payload: *mut u64) -> Status {
    let fields = data(fiber);
    let mut index = 0;
    while let Some(value) = fields.args.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, value, ne, payload) };
        index = index.wrapping_add(1);
    }
    let cells = [fields.previous_fiber, fields.error, fields.block, fields.thread, fields.thread_storage];
    let mut index = 0;
    while let Some(&cell) = cells.get(index) {
        unsafe { crate::nat_rust_visit_cell(visitor, cell, ne, payload) };
        index = index.wrapping_add(1);
    }
    unsafe { crate::nat_rust_visit_value(visitor, fields.attributes.storage, ne, payload) };
    let status = unsafe { crate::array_storage::nat_rust_trace_array_storage(&fields.args_stack, visitor, ne, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { crate::env::nat_rust_trace_fiber_match_scopes(fields.match_scopes.as_ptr().cast(), visitor, ne, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    // The running fiber's stack is its thread's stack, which the thread
    // scans; a finished fiber's stack holds nothing.
    let running = !fields.thread.is_null()
        && unsafe { (*crate::thread_object::thread_data(Value::from_bits(fields.thread as u64))).current_fiber } == fiber;
    if !running && fields.status != STATUS_TERMINATED {
        unsafe { nat_gc_scan_memory(visitor, fields.end_of_stack, fields.start_of_stack, fields.asan_fake_stack_start) };
    }
    Status::Ok
}

/// Releases a fiber's argument stacks, match scopes, and coroutine.
///
/// # Safety
///
/// `fiber` is a Fiber being collected.
pub(crate) unsafe fn drop_fiber(fiber: *mut c_void) {
    let fields = data(fiber);
    unsafe {
        crate::env::nat_rust_drop_fiber_match_scopes(fields.match_scopes.as_mut_ptr().cast());
        crate::array_storage::nat_rust_array_storage_drop(&mut fields.args_stack);
        crate::array_storage::nat_rust_array_storage_drop(&mut fields.args);
    }
    // Fiber#initialize can raise before the coroutine exists.
    if !fields.coroutine.is_null() {
        unsafe { mco_destroy(fields.coroutine) };
    }
}

/// The current fiber's recursion-guard slot.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_fiber_recursion_slot() -> *mut c_void {
    core::ptr::addr_of_mut!(data(crate::thread_object::current_fiber()).recursion).cast()
}

/// The current thread's fiber scheduler (nil when there is none).
#[no_mangle]
pub(crate) extern "C" fn nat_rust_fiber_scheduler() -> Value {
    unsafe { (*crate::thread_object::thread_data(crate::thread_object::current_thread_value())).fiber_scheduler }
}

/// Whether blocking operations should go through the fiber scheduler.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_fiber_scheduler_is_relevant() -> bool {
    !data(crate::thread_object::current_fiber()).attributes.blocking && !nat_rust_fiber_scheduler().is_nil()
}

/// The current fiber's innermost instance_eval scope, or null.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_current_instance_eval_scope() -> *mut c_void {
    let fiber = crate::thread_object::current_fiber();
    if fiber.is_null() { core::ptr::null_mut() } else { data(fiber).instance_eval_scope }
}

fn data(fiber: *mut c_void) -> &'static mut FiberData {
    unsafe { &mut *fiber.cast::<u8>().wrapping_add(FIBER_DATA_OFFSET).cast::<FiberData>() }
}

fn current_thread() -> &'static mut crate::thread_object::ThreadData {
    unsafe { &mut *crate::thread_object::thread_data(nat_rust_thread_current()) }
}

fn fiber_error<T>(env: *mut c_void, message: &[u8], ne: Ne) -> RubyResult<T> {
    crate::errors::raise(env, c"FiberError", &[crate::errors::Part::Text(message)], ne)
}

// Replaces the values the fiber hands to whoever resumes it next.
fn set_args(fiber: *mut c_void, values: *const Value, count: usize) {
    let args = &mut data(fiber).args;
    args.truncate(0);
    let mut index = 0;
    while index < count {
        args.push(unsafe { values.add(index).read() });
        index = index.wrapping_add(1);
    }
}

// The value a resume or yield returns: nil, the one value, or an Array.
fn transferred_value(fiber: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let args = &data(fiber).args;
    match args.len() {
        0 => Ok(Value::NIL),
        1 => Ok(args.get(0).unwrap_or(Value::NIL)),
        count => {
            let (handle, array) = crate::array_object::ArrayHandle::create(count, ne)?;
            let _lock = crate::gc::GcLock::new();
            let mut index = 0;
            while let Some(value) = args.get(index) {
                unsafe { handle.push_locked(value) };
                index = index.wrapping_add(1);
            }
            Ok(array)
        }
    }
}

// Makes `fiber` the thread's running fiber, with its own argument stack and
// stack bounds for the collector.
fn make_current(fiber: *mut c_void) {
    let thread = current_thread();
    thread.current_fiber = fiber;
    unsafe { nat_rust_set_current_arg_stack(&mut data(fiber).args_stack) };
    thread.start_of_stack = data(fiber).start_of_stack;
}

fn swap_to_previous(fiber: *mut c_void, values: *const Value, count: usize) {
    let previous = data(fiber).previous_fiber;
    {
        let _lock = crate::gc::GcLock::new();
        set_args(previous, values, count);
        make_current(previous);
    }
    data(fiber).previous_fiber = core::ptr::null_mut();
}

fn start_switch(from: Option<*mut c_void>, to: *mut c_void) {
    let save = match from {
        Some(fiber) => &mut data(fiber).asan_fake_stack_start as *mut *mut c_void,
        None => core::ptr::null_mut(),
    };
    unsafe { nat_fiber_start_switch(save, data(to).asan_stack_base, data(to).asan_stack_size) };
}

fn finish_switch(from: *mut c_void, to: *mut c_void) {
    let from = data(from);
    unsafe { nat_fiber_finish_switch(data(to).asan_fake_stack_start, &mut from.asan_stack_base, &mut from.asan_stack_size) };
}

// The values the block runs with, copied from the fiber's transfer slots.
fn copy_args(fiber: *mut c_void, ne: Ne) -> RubyResult<crate::args::Args> {
    push_storage(&data(fiber).args, ne)
}

/// Pushes the values in `storage` as a new argument frame.
pub(crate) fn push_storage(storage: &ArrayStorage, ne: Ne) -> RubyResult<crate::args::Args> {
    let count = storage.len();
    let first = storage.get(0).map_or(core::ptr::null(), |_| storage.data_pointer());
    unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(first), count, false, ne) }
}

/// The exception to report for an exit that reached the root of a fiber or
/// thread. A `return` can't leave it, since the method it targets is on
/// another stack, so it becomes `LocalJumpError: unexpected return`.
pub(crate) fn root_exit_exception(env: *mut c_void, exit: crate::RubyExit, ne: Ne) -> u64 {
    match exit {
        crate::RubyExit::Exception(exception) if !unsafe { crate::exception_object::is_return_jump(exception) } => exception,
        crate::RubyExit::Exception(_) | crate::RubyExit::Throw(_) => {
            let error: RubyResult<Value> =
                crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"unexpected return")], ne);
            match error {
                Err(crate::RubyExit::Exception(exception)) => exception,
                _ => unsafe { abort() },
            }
        }
        crate::RubyExit::NativeException => {
            unsafe { crate::errors::write_stderr(b"[FATAL] a native exception escaped to the root of a fiber or thread\n") };
            unsafe { abort() }
        }
    }
}

// Runs the fiber's block on its own stack, then hands the result (or the
// exception that ended it) back to the resuming fiber. minicoro returns to
// that fiber when this function returns.
unsafe extern "C" fn fiber_entry(coroutine: *mut c_void) {
    let fiber = unsafe { nat_fiber_coroutine_user_data(coroutine) };
    let previous = data(fiber).previous_fiber;
    finish_switch(previous, fiber);
    {
        let _lock = crate::gc::GcLock::new();
        current_thread().start_of_stack = data(fiber).start_of_stack;
        data(fiber).asan_fake_stack_start = unsafe { nat_fiber_current_fake_stack() };
        data(fiber).status = RESUMED;
    }

    // A fiber's backtrace ends at its root, as in Ruby: the resuming frame
    // lives on another stack and may be gone by the time this one runs.
    let mut env = crate::env::StackEnv::detached();
    let env = core::ptr::addr_of_mut!(env).cast::<c_void>();
    // A zeroed std::exception_ptr is empty.
    let mut native_exception: u64 = 0;
    let ne = core::ptr::addr_of_mut!(native_exception).cast::<c_void>();
    let outcome = (|| {
        let frame = copy_args(fiber, ne)?;
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut payload = 0;
        let status = unsafe {
            crate::block::nat_rust_run_block_checked(
                data(fiber).block, env, core::ptr::addr_of_mut!(args).cast(), core::ptr::null_mut(), Value::NIL, false, ne,
                &mut payload,
            )
        };
        crate::read_value_outcome(status, payload)
    })();
    let result = match outcome {
        Ok(value) => Some(value),
        Err(exit) => {
            data(fiber).error = root_exit_exception(env, exit, ne) as *mut c_void;
            None
        }
    };

    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        data(fiber).status = TERMINATED as u32;
        data(fiber).end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast();
    }
    match result {
        Some(value) => swap_to_previous(fiber, &value, 1),
        None => swap_to_previous(fiber, core::ptr::null(), 0),
    }
    start_switch(None, previous);
}

fn initialize(env: *mut c_void, fiber: Value, keywords: crate::rust_method::Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if block.is_null() {
        return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"called without a block")], ne);
    }
    let fiber_cell = fiber.to_bits() as *mut c_void;
    let fields = data(fiber_cell);
    fields.block = block;
    if let Some(blocking) = keywords.get(0) {
        fields.attributes.blocking = blocking.is_truthy();
    }
    let (file, line) = unsafe { crate::env::env_location(env) };
    fields.attributes.file = file;
    fields.attributes.line = line;
    if let Some(storage) = keywords.get(1) {
        if !storage.is_nil() {
            data(fiber_cell).attributes.storage = validate_storage(env, storage, ne)?;
        }
    }
    let fields = data(fiber_cell);
    fields.thread = unsafe { nat_rust_thread_current() }.to_bits() as *mut c_void;

    let mut stack_start = core::ptr::null_mut();
    let coroutine = unsafe { nat_fiber_coroutine_create(fiber_entry, fiber_cell, STACK_SIZE, &mut stack_start) };
    if coroutine.is_null() {
        return fiber_error(env, b"can't alloc machine stack to fiber", ne);
    }
    fields.coroutine = coroutine;
    fields.start_of_stack = stack_start;
    fields.end_of_stack = stack_start.cast::<u8>().wrapping_sub(STACK_SIZE).cast();
    if unsafe { nat_fiber_sanitized() } != 0 {
        fields.asan_stack_base = stack_start;
        fields.asan_stack_size = STACK_SIZE;
    }
    Ok(fiber)
}

fn resume(env: *mut c_void, fiber: Value, args: crate::rust_method::MethodArgs, ne: Ne) -> RubyResult<Value> {
    let fiber = fiber.to_bits() as *mut c_void;
    let fields = data(fiber);
    if fields.thread != unsafe { nat_rust_thread_current() }.to_bits() as *mut c_void {
        return fiber_error(env, b"fiber called across threads", ne);
    }
    if fields.status == TERMINATED as u32 {
        return fiber_error(env, b"dead fiber called", ne);
    }
    if !fields.previous_fiber.is_null() {
        return fiber_error(env, b"attempt to resume the current fiber", ne);
    }
    let thread = current_thread();
    if fiber == thread.main_fiber() {
        return fiber_error(env, b"attempt to resume a resuming fiber", ne);
    }

    let suspending = crate::thread_object::current_fiber();
    fields.previous_fiber = suspending;
    start_switch(Some(suspending), fiber);
    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        let (values, count) = args.values();
        set_args(fiber, values, count);
        make_current(fiber);
        data(suspending).end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast();
    }

    if unsafe { mco_resume(data(fiber).coroutine) } != MCO_SUCCESS {
        unsafe { abort() };
    }

    let new_current = crate::thread_object::current_fiber();
    finish_switch(fiber, new_current);
    let error = data(fiber).error;
    if !error.is_null() {
        unsafe { crate::env::raise_prepared(env, error as u64, ne) }?;
    }
    transferred_value(new_current, ne)
}

fn fiber_yield(env: *mut c_void, args: crate::rust_method::MethodArgs, ne: Ne) -> RubyResult<Value> {
    let fiber = crate::thread_object::current_fiber();
    let previous = data(fiber).previous_fiber;
    if previous.is_null() {
        return fiber_error(env, b"can't yield from root fiber", ne);
    }
    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        data(fiber).status = SUSPENDED;
        data(fiber).end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast();
        let (values, count) = args.values();
        swap_to_previous(fiber, values, count);
    }
    start_switch(Some(fiber), previous);
    if unsafe { mco_yield(mco_running()) } != MCO_SUCCESS {
        unsafe { abort() };
    }
    let new_current = crate::thread_object::current_fiber();
    finish_switch(data(new_current).previous_fiber, new_current);
    transferred_value(new_current, ne)
}

rust_method!(nat_rust_fiber_initialize, |env, fiber, _, keywords, block, ne| initialize(env, fiber, keywords, block, ne));
rust_method!(nat_rust_fiber_resume, |env, fiber, args, _, _, ne| resume(env, fiber, args, ne));
rust_method!(nat_rust_fiber_yield, |env, _, args, _, _, ne| fiber_yield(env, args, ne));

/// Asks the current block call to run again (`redo`).
pub(crate) fn set_redo_flag() {
    data(crate::thread_object::current_fiber()).redo_flag = true;
}

/// Whether `redo` was requested since the last check, clearing the request.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_take_block_redo(fiber: *mut c_void) -> bool {
    core::mem::replace(&mut data(fiber).redo_flag, false)
}
