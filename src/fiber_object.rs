// Fibers: creating and switching between coroutines, storage and Fiber.[],
// the blocking flag, the scheduler, status, and inspect. minicoro and the
// sanitizer hooks are reached through fiber_switch.c.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    integer_methods::integer_error,
    rust_method::rust_method,
    send_with_arguments, top_level_constant,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void, CStr};

// Shared with the native FiberObject, which marks the storage hash.
#[repr(C)]
#[derive(Clone, Copy)]
struct FiberAttributes {
    storage: Value,
    file: *const c_char,
    line: usize,
    blocking: bool,
}

extern "C" {
    fn strlen(text: *const c_char) -> usize;
}

const TERMINATED: u8 = 3;

fn attributes(fiber: Value) -> FiberAttributes {
    unsafe { *nat_rust_fiber_attributes(fiber) }
}

// Changes a Fiber's attributes. `change` must not touch other Fibers.
fn update_attributes(fiber: Value, change: impl FnOnce(&mut FiberAttributes)) {
    change(unsafe { &mut *nat_rust_fiber_attributes(fiber) });
}

fn storage_of(fiber: Value) -> Value {
    let storage = attributes(fiber).storage;
    if storage.to_bits() == 0 { Value::NIL } else { storage }
}

fn current() -> Value {
    crate::thread_object::current_fiber_value()
}

fn raise_message<T>(env: crate::env::EnvRef, class: &CStr, message: Value) -> RubyResult<T> {
    let class = top_level_constant(env, class)?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }?;
    crate::abort()
}

fn is_a(env: crate::env::EnvRef, value: Value, class: &CStr) -> RubyResult<bool> {
    let class = top_level_constant(env, class)?;
    Ok(send_with_arguments(env, value, c"is_a?", &[class])?.is_truthy())
}

// Fiber storage keys are Symbols; Strings convert.
fn storage_key(env: crate::env::EnvRef, key: Value) -> RubyResult<Value> {
    let mut key = key;
    if crate::object::is_string(key) || crate::responds_to(env, key, c"to_str")? {
        let string = coerce_value(env, key, ValueConversion::String)?;
        key = send_with_arguments(env, string, c"to_sym", &[])?;
    }
    if !is_a(env, key, c"Symbol")? {
        let message = crate::format_start(c"wrong argument type ")?;
        let class = send_with_arguments(env, key, c"class", &[])?;
        send_with_arguments(env, message, c"<<", &[send_with_arguments(env, class, c"inspect", &[])?])?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Symbol)")?])?;
        return raise_message(env, c"TypeError", message);
    }
    Ok(key)
}

/// Validates a storage hash for Fiber.new and Fiber#storage=: a mutable Hash
/// with Symbol keys.
fn validate_storage(env: crate::env::EnvRef, storage: Value) -> RubyResult<Value> {
    if !is_a(env, storage, c"Hash")? {
        return integer_error(env, c"TypeError", c"storage must be a hash");
    }
    if crate::object::value_is_frozen(storage) {
        return integer_error(env, c"FrozenError", c"storage must not be frozen");
    }
    let keys = send_with_arguments(env, storage, c"keys", &[])?;
    let count = Gc::<ArrayObject>::from_value(keys).map(|handle| handle.len()).unwrap_or(0);
    let mut index = 0;
    while index < count {
        let key = Gc::<ArrayObject>::from_value(keys).and_then(|handle| handle.get(index)).unwrap_or(Value::NIL);
        if !is_a(env, key, c"Symbol")? {
            return integer_error(env, c"TypeError", c"wrong argument type Object (expected Symbol)");
        }
        index = index.wrapping_add(1);
    }
    Ok(storage)
}

// Fiber[key] looks through the current fiber and the fibers that resumed it.
fn fiber_get(env: crate::env::EnvRef, key: Value) -> RubyResult<Value> {
    let key = storage_key(env, key)?;
    let mut fiber = current();
    loop {
        let storage = storage_of(fiber);
        if !storage.is_nil() && send_with_arguments(env, storage, c"key?", &[key])?.is_truthy() {
            return send_with_arguments(env, storage, c"[]", &[key]);
        }
        let previous = crate::fiber_object::fiber_previous(fiber);
        if previous.is_nil() {
            return Ok(Value::NIL);
        }
        fiber = previous;
    }
}

fn fiber_set(env: crate::env::EnvRef, key: Value, value: Value) -> RubyResult<Value> {
    let key = storage_key(env, key)?;
    let fiber = current();
    if storage_of(fiber).is_nil() {
        let hash = top_level_constant(env, c"Hash")?;
        let value = send_with_arguments(env, hash, c"new", &[])?;
        update_attributes(fiber, |attributes| attributes.storage = value);
    }
    let storage = storage_of(fiber);
    if value.is_nil() {
        send_with_arguments(env, storage, c"delete", &[key])?;
    } else {
        send_with_arguments(env, storage, c"[]=", &[key, value])?;
    }
    Ok(value)
}

fn fiber_storage(env: crate::env::EnvRef, fiber: Value) -> RubyResult<Value> {
    let mut fiber_in_chain = current();
    if fiber.to_bits() != fiber_in_chain.to_bits() {
        return integer_error(env, c"ArgumentError", c"Fiber storage can only be accessed from the Fiber it belongs to");
    }
    loop {
        let storage = storage_of(fiber_in_chain);
        if !storage.is_nil() {
            return Ok(storage);
        }
        let previous = crate::fiber_object::fiber_previous(fiber_in_chain);
        if previous.is_nil() {
            return Ok(Value::NIL);
        }
        fiber_in_chain = previous;
    }
}

fn set_storage(env: crate::env::EnvRef, fiber: Value, storage: Value) -> RubyResult<Value> {
    if storage.is_nil() {
        update_attributes(fiber, |attributes| attributes.storage = Value::from_bits(0));
        return Ok(Value::NIL);
    }
    let value = validate_storage(env, storage)?;
    update_attributes(fiber, |attributes| attributes.storage = value);
    Ok(storage)
}

// Restores the fiber's blocking flag when Fiber.blocking's block finishes.
struct Unblock(Value);

impl Drop for Unblock {
    fn drop(&mut self) {
        update_attributes(self.0, |attributes| attributes.blocking = false);
    }
}

fn blocking(block: crate::Block<'_>) -> RubyResult<Value> {
    let fiber = current();
    if attributes(fiber).blocking {
        return block.run(&[fiber]);
    }
    update_attributes(fiber, |attributes| attributes.blocking = true);
    let _unblock = Unblock(fiber);
    block.run(&[fiber])
}

fn set_scheduler(env: crate::env::EnvRef, scheduler: Value) -> RubyResult<Value> {
    if !scheduler.is_nil() {
        let required: [(&CStr, &CStr); 4] = [
            (c"block", c"Scheduler must implement #block"),
            (c"unblock", c"Scheduler must implement #unblock"),
            (c"kernel_sleep", c"Scheduler must implement #kernel_sleep"),
            (c"io_wait", c"Scheduler must implement #io_wait"),
        ];
        let mut index = 0;
        while let Some(&(method, message)) = required.get(index) {
            if !crate::responds_to(env, scheduler, method)? {
                return integer_error(env, c"ArgumentError", message);
            }
            index = index.wrapping_add(1);
        }
        if !crate::responds_to(env, scheduler, c"fiber_interrupt")? {
            let message = crate::format_start(c"Scheduler should implement #fiber_interrupt")?;
                        crate::errors::nat_rust_env_warn_message(env, message)?;
        }
    }
    unsafe { (*crate::thread_object::thread_data(crate::thread_object::current_thread_value())).fiber_scheduler = scheduler };
    Ok(scheduler)
}

fn status_name(fiber: Value) -> &'static CStr {
    match crate::fiber_object::fiber_status(fiber) {
        0 => c"created",
        1 => c"resumed",
        2 => c"suspended",
        _ => c"terminated",
    }
}

// "#<Fiber:0x... file:line", shared by inspect and hash.
fn description(env: crate::env::EnvRef, fiber: Value) -> RubyResult<Value> {
    let output = crate::format_start(c"#<")?;
    let push = |part: Value| send_with_arguments(env, output, c"<<", &[part]).map(|_| ());
    let class = send_with_arguments(env, fiber, c"class", &[])?;
    push(send_with_arguments(env, class, c"inspect", &[])?)?;
    push(crate::format_start(c":0x")?)?;
    let id = send_with_arguments(env, fiber, c"object_id", &[])?;
    push(send_with_arguments(env, id, c"to_s", &[Value::from_fixnum(16)])?)?;
    let state = attributes(fiber);
    if !state.file.is_null() && state.line != 0 {
        let (file, line) = (state.file, state.line);
        push(crate::format_start(c" ")?)?;
        let name = unsafe { crate::string_object::string_from_bytes(
            file.cast(),
            strlen(file),
            crate::string_object::utf8_encoding(),
        ) }?;
        push(name)?;
        push(crate::format_start(c":")?)?;
        push(send_with_arguments(env, Value::from_fixnum(line as i64), c"to_s", &[])?)?;
    }
    Ok(output)
}

fn fiber_inspect(env: crate::env::EnvRef, fiber: Value) -> RubyResult<Value> {
    let output = description(env, fiber)?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(c" (")?])?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(status_name(fiber))?])?;
    send_with_arguments(env, output, c"<<", &[crate::format_start(c")>")?])?;
    Ok(output)
}

rust_method!(nat_rust_fiber_get, |env, _, args, _, _| fiber_get(env, args.get(0)));
rust_method!(nat_rust_fiber_set, |env, _, args, _, _| fiber_set(env, args.get(0), args.get(1)));
rust_method!(nat_rust_fiber_blocking, |_, _, _, _, block| blocking(block));
rust_method!(nat_rust_fiber_blocking_current_p, |_, _, _, _, _| {
    Ok(if attributes(current()).blocking { Value::from_fixnum(1) } else { Value::from_bool(false) })
});
rust_method!(nat_rust_fiber_current_method, |_, _, _, _, _| Ok(current()));
rust_method!(nat_rust_fiber_scheduler_method, |_, _, _, _, _| Ok(nat_rust_fiber_scheduler()));
rust_method!(nat_rust_fiber_set_scheduler_method, |env, _, args, _, _| set_scheduler(env, args.get(0)));
rust_method!(nat_rust_fiber_alive_p, |_, fiber, _, _, _| Ok(Value::from_bool(crate::fiber_object::fiber_status(fiber) != TERMINATED)));
rust_method!(nat_rust_fiber_blocking_p, |_, fiber, _, _, _| Ok(Value::from_bool(attributes(fiber).blocking)));
rust_method!(nat_rust_fiber_hash, |env, fiber, _, _, _| {
    let text = description(env, fiber)?;
    send_with_arguments(env, text, c"hash", &[])
});
rust_method!(nat_rust_fiber_status_method, |_, fiber, _, _, _| crate::value::intern_method_name(status_name(fiber)));
rust_method!(nat_rust_fiber_storage, |env, fiber, _, _, _| fiber_storage(env, fiber));
rust_method!(nat_rust_fiber_set_storage, |env, fiber, args, _, _| set_storage(env, fiber, args.get(0)));
rust_method!(nat_rust_fiber_inspect, |env, fiber, _, _, _| fiber_inspect(env, fiber));

pub(crate) fn fiber_previous(fiber: Value) -> Value {
    let previous = fiber_field(fiber.to_bits() as *mut c_void, |fields| fields.previous_fiber);
    if previous.is_null() { Value::NIL } else { Value::from_bits(previous as u64) }
}

pub(crate) fn fiber_status(fiber: Value) -> u8 {
    fiber_field(fiber.to_bits() as *mut c_void, |fields| fields.status) as u8
}

fn nat_rust_fiber_attributes(fiber: Value) -> *mut FiberAttributes {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(fiber.to_bits() as *mut c_void)).attributes) }
}

/// The current fiber's innermost module_eval scope slot.
pub(crate) fn module_eval_slot() -> *mut *mut crate::module_object::ModuleEvalScope {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(crate::thread_object::current_fiber())).module_eval_scope) }.cast()
}

/// The current fiber's innermost instance_eval scope slot.
pub(crate) fn instance_eval_slot() -> *mut *mut crate::object::InstanceEvalScope {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(crate::thread_object::current_fiber())).instance_eval_scope) }.cast()
}

/// The current fiber's method_missing dispatch slot, or null before threads
/// are set up.
pub(crate) fn missing_dispatch_slot() -> *mut *mut crate::value::MissingDispatch {
    let fiber = crate::thread_object::current_fiber();
    if fiber.is_null() {
        return core::ptr::null_mut();
    }
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(fiber)).missing_dispatch) }.cast()
}

/// The current fiber's foreign match scopes, or null before threads are set
/// up.
pub(crate) fn current_match_scopes() -> *mut c_void {
    let fiber = crate::thread_object::current_fiber();
    if fiber.is_null() {
        return core::ptr::null_mut();
    }
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(fiber)).match_scopes) }.cast()
}

use crate::array_storage::ArrayStorage;

/// A fiber's fields after the object header.
#[repr(C)]
pub(crate) struct FiberData {
    args_stack: ArrayStorage,
    block: Option<crate::block::BlockRef>,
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

#[repr(C)]
struct FiberObject {
    base: crate::object::RObject,
    data: FiberData,
}

unsafe impl crate::object::ObjectType for FiberObject {
    const TYPE: core::ffi::c_int = FIBER;
}

// A Fiber's fields; aborts for anything else.
fn fiber_fields(fiber: *mut c_void) -> *mut FiberData {
    let Some(fiber) = crate::object::Gc::<FiberObject>::from_value(Value::from_bits(fiber as u64)) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*fiber.as_ptr()).data) }
}

const _: () = assert!(core::mem::offset_of!(FiberObject, data) == 48 && core::mem::size_of::<FiberData>() == 232);

/// The fiber's fiber-local storage slot.
pub(crate) fn thread_storage_slot(fiber: *mut c_void) -> *mut *mut c_void {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(fiber)).thread_storage) }
}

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
    fn nat_rust_set_current_arg_stack(stack: *mut c_void);
    fn mco_destroy(coroutine: *mut c_void) -> core::ffi::c_int;
    fn nat_gc_scan_memory(visitor: *mut c_void, start: *const c_void, end: *const c_void, fake_stack: *mut c_void);
}

const FIBER: core::ffi::c_int = 14;
const FIBER_SIZE: usize = core::mem::size_of::<FiberObject>();
const STATUS_TERMINATED: u32 = 3;

/// A new fiber of class `klass`, not yet started.
pub(crate) fn create_fiber(klass: *mut c_void) -> RubyResult<*mut c_void> {
    let cell = crate::object::allocate_object(klass, FIBER, FIBER_SIZE)?.cast::<c_void>();
    unsafe {
        fiber_fields(cell).write(FiberData {
            args_stack: ArrayStorage::empty(),
            block: None,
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
pub(crate) unsafe extern "C" fn nat_rust_construct_fiber(klass: Value, payload: *mut u64) -> Status {
    let outcome = create_fiber(klass.to_bits() as *mut c_void).map(|fiber| Value::from_bits(fiber as u64));
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// A thread's main fiber, which runs on the thread's own stack from
/// `start_of_stack`. Startup and new threads call this.
///
/// # Safety
///
/// `thread` is a live Thread.
pub(crate) unsafe fn nat_rust_create_main_fiber(thread: *mut c_void, start_of_stack: *mut c_void) -> *mut c_void {
    let mut frame = crate::env::StackEnv::detached();
    let klass = crate::top_level_constant(frame.as_env(), c"Fiber").map(|class| class.to_bits() as *mut c_void);
    let Ok(fiber) = klass.and_then(|klass| create_fiber(klass)) else {
        crate::errors::write_stderr(b"[FATAL] could not create a main fiber\n");
        crate::abort();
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
pub(crate) unsafe fn nat_rust_attach_main_fiber(fiber: *mut c_void, thread: *mut c_void, start_of_stack: *mut c_void) {
    let fake_stack = unsafe { nat_fiber_current_fake_stack() };
    update_fiber(fiber, |fields| {
        fields.start_of_stack = start_of_stack;
        fields.thread = thread;
        fields.asan_fake_stack_start = fake_stack;
    });
    unsafe { nat_rust_set_current_arg_stack(core::ptr::addr_of_mut!((*fiber_fields(fiber)).args_stack).cast()) };
}

/// The ASan fake stack of the fiber, or null.
pub(crate) fn nat_rust_fiber_fake_stack(fiber: *mut c_void) -> *mut c_void {
    if fiber.is_null() { core::ptr::null_mut() } else { fiber_field(fiber, |fields| fields.asan_fake_stack_start) }
}

/// Marks what a fiber references, including its suspended stack.
///
/// # Safety
///
/// `fiber` is a live Fiber and `visitor` comes from the collector.
pub(crate) unsafe fn trace_fiber(fiber: *mut c_void, visitor: *mut c_void, payload: *mut u64) -> Status {
    let fields = unsafe { &*fiber_fields(fiber) };
    let mut index = 0;
    while let Some(value) = fields.args.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, value, payload) };
        index = index.wrapping_add(1);
    }
    let cells = [fields.previous_fiber, fields.error, crate::gc::cell_ptr(fields.block), fields.thread, fields.thread_storage];
    let mut index = 0;
    while let Some(&cell) = cells.get(index) {
        unsafe { crate::nat_rust_visit_cell(visitor, cell, payload) };
        index = index.wrapping_add(1);
    }
    unsafe { crate::nat_rust_visit_value(visitor, fields.attributes.storage, payload) };
    let status = unsafe { fields.args_stack.trace(visitor, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { crate::env::nat_rust_trace_fiber_match_scopes(fields.match_scopes.as_ptr().cast(), visitor, payload) };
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
    let fields = unsafe { &mut *fiber_fields(fiber) };
    unsafe {
        crate::env::nat_rust_drop_fiber_match_scopes(fields.match_scopes.as_mut_ptr().cast());
        fields.args_stack.free_buffer();
        fields.args.free_buffer();
    }
    // Fiber#initialize can raise before the coroutine exists.
    if !fields.coroutine.is_null() {
        unsafe { mco_destroy(fields.coroutine) };
    }
}

/// The current fiber's recursion-guard slot.
pub(crate) fn nat_rust_fiber_recursion_slot() -> *mut c_void {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(crate::thread_object::current_fiber())).recursion) }.cast()
}

/// The current thread's fiber scheduler (nil when there is none).
pub(crate) fn nat_rust_fiber_scheduler() -> Value {
    unsafe { (*crate::thread_object::thread_data(crate::thread_object::current_thread_value())).fiber_scheduler }
}

/// Whether blocking operations should go through the fiber scheduler.
pub(crate) fn nat_rust_fiber_scheduler_is_relevant() -> bool {
    !fiber_field(crate::thread_object::current_fiber(), |fields| fields.attributes.blocking) && !nat_rust_fiber_scheduler().is_nil()
}

// Reads a Fiber's fields. `read` must not switch fibers or run Ruby code.
fn fiber_field<T>(fiber: *mut c_void, read: impl FnOnce(&FiberData) -> T) -> T {
    read(unsafe { &*fiber_fields(fiber) })
}

// Changes a Fiber's fields, with the same rules as `fiber_field`.
fn update_fiber<R>(fiber: *mut c_void, change: impl FnOnce(&mut FiberData) -> R) -> R {
    change(unsafe { &mut *fiber_fields(fiber) })
}

// Changes the current thread's data. `change` must not run Ruby code.
fn update_current_thread(change: impl FnOnce(&mut crate::thread_object::ThreadData)) {
    change(unsafe { &mut *crate::thread_object::thread_data(crate::thread_object::current_thread_value()) });
}

fn current_main_fiber() -> *mut c_void {
    unsafe { (*crate::thread_object::thread_data(crate::thread_object::current_thread_value())).main_fiber() }
}

fn fiber_error<T>(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<T> {
    crate::errors::raise(env, c"FiberError", &[crate::errors::Part::Text(message)])
}

// Replaces the values the fiber hands to whoever resumes it next.
/// # Safety
///
/// `values` points to `count` readable values.
unsafe fn set_args(fiber: *mut c_void, values: *const Value, count: usize) {
    let values = if count == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(values, count) } };
    update_fiber(fiber, |fields| {
        fields.args.truncate(0);
        for &value in values {
            fields.args.push(value);
        }
    });
}

// The value a resume or yield returns: nil, the one value, or an Array.
fn transferred_value(fiber: *mut c_void) -> RubyResult<Value> {
    let values: alloc::vec::Vec<Value> = fiber_field(fiber, |fields| (0..fields.args.len()).filter_map(|index| fields.args.get(index)).collect());
    match values.len() {
        0 => Ok(Value::NIL),
        1 => Ok(values[0]),
        count => {
            let (handle, array) = Gc::<ArrayObject>::create(count)?;
            for value in values {
                handle.push(value);
            }
            Ok(array)
        }
    }
}

// Makes `fiber` the thread's running fiber, with its own argument stack and
// stack bounds for the collector.
fn make_current(fiber: *mut c_void) {
    let start_of_stack = fiber_field(fiber, |fields| fields.start_of_stack);
    update_current_thread(|thread| {
        thread.current_fiber = fiber;
        thread.start_of_stack = start_of_stack;
    });
    unsafe { nat_rust_set_current_arg_stack(core::ptr::addr_of_mut!((*fiber_fields(fiber)).args_stack).cast()) };
}

fn swap_to_previous(fiber: *mut c_void, values: *const Value, count: usize) {
    let previous = fiber_field(fiber, |fields| fields.previous_fiber);
    {
        let _lock = crate::gc::GcLock::new();
        unsafe { set_args(previous, values, count) };
        make_current(previous);
    }
    update_fiber(fiber, |fields| fields.previous_fiber = core::ptr::null_mut());
}

fn start_switch(from: Option<*mut c_void>, to: *mut c_void) {
    let save = match from {
        Some(fiber) => unsafe { core::ptr::addr_of_mut!((*fiber_fields(fiber)).asan_fake_stack_start) },
        None => core::ptr::null_mut(),
    };
    unsafe { nat_fiber_start_switch(save, fiber_field(to, |fields| fields.asan_stack_base), fiber_field(to, |fields| fields.asan_stack_size)) };
}

fn finish_switch(from: *mut c_void, to: *mut c_void) {
    let to_fake_stack = fiber_field(to, |fields| fields.asan_fake_stack_start);
    let from = fiber_fields(from);
    unsafe { nat_fiber_finish_switch(to_fake_stack, core::ptr::addr_of_mut!((*from).asan_stack_base), core::ptr::addr_of_mut!((*from).asan_stack_size)) };
}

// The values the block runs with, copied from the fiber's transfer slots.
fn copy_args(fiber: *mut c_void) -> RubyResult<crate::args::Args> {
    let values: alloc::vec::Vec<Value> = fiber_field(fiber, |fields| (0..fields.args.len()).filter_map(|index| fields.args.get(index)).collect());
    let source = crate::args::ArgsSource::tagged(&values);
    unsafe { crate::args::Args::push(&source, values.len(), false) }
}

/// Pushes the values in `storage` as a new argument frame.
pub(crate) fn push_storage(storage: &ArrayStorage) -> RubyResult<crate::args::Args> {
    let count = storage.len();
    let first = storage.get(0).map_or(core::ptr::null(), |_| storage.data_pointer());
    unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(first), count, false) }
}

/// The exception to report for an exit that reached the root of a fiber or
/// thread. A `return` can't leave it, since the method it targets is on
/// another stack, so it becomes `LocalJumpError: unexpected return`.
pub(crate) fn root_exit_exception(env: crate::env::EnvRef, exit: crate::RubyExit) -> u64 {
    match exit {
        crate::RubyExit::Exception(exception) if !unsafe { crate::exception_object::is_return_jump(exception) } => exception,
        crate::RubyExit::Exception(_) | crate::RubyExit::Throw(_) => {
            let error: RubyResult<Value> =
                crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"unexpected return")]);
            match error {
                Err(crate::RubyExit::Exception(exception)) => exception,
                _ => crate::abort(),
            }
        }
    }
}

// Runs the fiber's block on its own stack, then hands the result (or the
// exception that ended it) back to the resuming fiber. minicoro returns to
// that fiber when this function returns.
unsafe extern "C" fn fiber_entry(coroutine: *mut c_void) {
    let fiber = unsafe { nat_fiber_coroutine_user_data(coroutine) };
    let previous = fiber_field(fiber, |fields| fields.previous_fiber);
    finish_switch(previous, fiber);
    {
        let _lock = crate::gc::GcLock::new();
        let start_of_stack = fiber_field(fiber, |fields| fields.start_of_stack);
        update_current_thread(|thread| thread.start_of_stack = start_of_stack);
        update_fiber(fiber, |fields| fields.asan_fake_stack_start = unsafe { nat_fiber_current_fake_stack() });
        update_fiber(fiber, |fields| fields.status = RESUMED);
    }

    // A fiber's backtrace ends at its root, as in Ruby: the resuming frame
    // lives on another stack and may be gone by the time this one runs.
    let mut env = crate::env::StackEnv::detached();
    let env = env.as_env();
    let outcome = (|| {
        let frame = copy_args(fiber)?;
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut payload = 0;
        let status = unsafe {
            crate::block::nat_rust_run_block_checked(
                fiber_field(fiber, |fields| fields.block), env, core::ptr::addr_of_mut!(args).cast(), None, Value::NIL, false,
                &mut payload,
            )
        };
        crate::read_value_outcome(status, payload)
    })();
    let result = match outcome {
        Ok(value) => Some(value),
        Err(exit) => {
            update_fiber(fiber, |fields| fields.error = root_exit_exception(env, exit) as *mut c_void);
            None
        }
    };

    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        update_fiber(fiber, |fields| fields.status = TERMINATED as u32);
        update_fiber(fiber, |fields| fields.end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast());
    }
    match result {
        Some(value) => swap_to_previous(fiber, &value, 1),
        None => swap_to_previous(fiber, core::ptr::null(), 0),
    }
    start_switch(None, previous);
}

fn initialize(env: crate::env::EnvRef, fiber: Value, keywords: crate::rust_method::Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    if block.is_null() {
        return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"called without a block")]);
    }
    let fiber_cell = fiber.to_bits() as *mut c_void;
    let (file, line) = crate::env::env_location(env);
    let blocking = keywords.get(0).map(|blocking| blocking.is_truthy());
    update_fiber(fiber_cell, |fields| {
        fields.block = block.cell();
        if let Some(blocking) = blocking {
            fields.attributes.blocking = blocking;
        }
        fields.attributes.file = file;
        fields.attributes.line = line;
    });
    if let Some(storage) = keywords.get(1) {
        if !storage.is_nil() {
            let storage = validate_storage(env, storage)?;
            update_fiber(fiber_cell, |fields| fields.attributes.storage = storage);
        }
    }
    let thread = crate::thread_object::current_thread_value().to_bits() as *mut c_void;
    update_fiber(fiber_cell, |fields| fields.thread = thread);

    let mut stack_start = core::ptr::null_mut();
    let coroutine = unsafe { nat_fiber_coroutine_create(fiber_entry, fiber_cell, STACK_SIZE, &mut stack_start) };
    if coroutine.is_null() {
        return fiber_error(env, b"can't alloc machine stack to fiber");
    }
    let sanitized = unsafe { nat_fiber_sanitized() } != 0;
    update_fiber(fiber_cell, |fields| {
        fields.coroutine = coroutine;
        fields.start_of_stack = stack_start;
        fields.end_of_stack = stack_start.cast::<u8>().wrapping_sub(STACK_SIZE).cast();
        if sanitized {
            fields.asan_stack_base = stack_start;
            fields.asan_stack_size = STACK_SIZE;
        }
    });
    Ok(fiber)
}

fn resume(env: crate::env::EnvRef, fiber: Value, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let fiber = fiber.to_bits() as *mut c_void;
    let (thread, status, previous) = fiber_field(fiber, |fields| (fields.thread, fields.status, fields.previous_fiber));
    if thread != crate::thread_object::current_thread_value().to_bits() as *mut c_void {
        return fiber_error(env, b"fiber called across threads");
    }
    if status == TERMINATED as u32 {
        return fiber_error(env, b"dead fiber called");
    }
    if !previous.is_null() {
        return fiber_error(env, b"attempt to resume the current fiber");
    }
    if fiber == current_main_fiber() {
        return fiber_error(env, b"attempt to resume a resuming fiber");
    }

    let suspending = crate::thread_object::current_fiber();
    update_fiber(fiber, |fields| fields.previous_fiber = suspending);
    start_switch(Some(suspending), fiber);
    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        let (values, count) = args.values();
        unsafe { set_args(fiber, values, count) };
        make_current(fiber);
        update_fiber(suspending, |fields| fields.end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast());
    }

    if unsafe { mco_resume(fiber_field(fiber, |fields| fields.coroutine)) } != MCO_SUCCESS {
        crate::abort();
    }

    let new_current = crate::thread_object::current_fiber();
    finish_switch(fiber, new_current);
    let error = fiber_field(fiber, |fields| fields.error);
    if !error.is_null() {
        unsafe { crate::env::raise_prepared(env, error as u64) }?;
    }
    transferred_value(new_current)
}

fn fiber_yield(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let fiber = crate::thread_object::current_fiber();
    let previous = fiber_field(fiber, |fields| fields.previous_fiber);
    if previous.is_null() {
        return fiber_error(env, b"can't yield from root fiber");
    }
    let mut end_of_stack: usize = 0;
    {
        let _lock = crate::gc::GcLock::new();
        update_fiber(fiber, |fields| fields.status = SUSPENDED);
        update_fiber(fiber, |fields| fields.end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast());
        let (values, count) = args.values();
        swap_to_previous(fiber, values, count);
    }
    start_switch(Some(fiber), previous);
    if unsafe { mco_yield(mco_running()) } != MCO_SUCCESS {
        crate::abort();
    }
    let new_current = crate::thread_object::current_fiber();
    finish_switch(fiber_field(new_current, |fields| fields.previous_fiber), new_current);
    transferred_value(new_current)
}

rust_method!(nat_rust_fiber_initialize, |env, fiber, _, keywords, block| initialize(env, fiber, keywords, block));
rust_method!(nat_rust_fiber_resume, |env, fiber, args, _, _| resume(env, fiber, args));
rust_method!(nat_rust_fiber_yield, |env, _, args, _, _| fiber_yield(env, args));

/// Asks the current block call to run again (`redo`).
pub(crate) fn set_redo_flag() {
    update_fiber(crate::thread_object::current_fiber(), |fields| fields.redo_flag = true);
}

/// Whether `redo` was requested since the last check, clearing the request.
pub(crate) fn nat_rust_take_block_redo(fiber: *mut c_void) -> bool {
    update_fiber(fiber, |fields| core::mem::replace(&mut fields.redo_flag, false))
}
