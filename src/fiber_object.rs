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
    RubyResult, Value,
};
use core::ffi::{c_char, c_void, CStr};
use core::sync::atomic::{AtomicPtr, Ordering};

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
    if storage.to_bits() == 0 {
        Value::NIL
    } else {
        storage
    }
}

fn current() -> Value {
    crate::thread_object::current_fiber_value()
}

fn raise_message<T>(env: crate::env::EnvRef, class: &CStr, message: Value) -> RubyResult<T> {
    let class = top_level_constant(env, class)?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)?;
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
    crate::thread_object::thread_data(crate::thread_object::current_thread_value()).set_fiber_scheduler(scheduler);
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
        let name = unsafe { crate::string_object::string_from_bytes(file.cast(), strlen(file), crate::string_object::utf8_encoding()) }?;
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
    if previous.is_null() {
        Value::NIL
    } else {
        Value::from_bits(previous as u64)
    }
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

/// The active C extension's stack frame is scoped to its fiber.
#[no_mangle]
pub(crate) extern "C" fn nat_c_extension_frame_slot() -> *mut *mut c_void {
    unsafe { core::ptr::addr_of_mut!((*fiber_fields(crate::thread_object::current_fiber())).c_extension_frame) }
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
    asan_fake_stack_start: *mut c_void,
    asan_stack_base: *mut c_void,
    asan_stack_size: usize,
    status: u32,
    args: ArrayStorage,
    previous_fiber: *mut c_void,
    resuming: *mut c_void,
    switch_from: *mut c_void,
    context: *mut c_void,
    current_exception: *mut c_void,
    recursion: *mut c_void,
    module_eval_scope: *mut c_void,
    instance_eval_scope: *mut c_void,
    missing_dispatch: *mut c_void,
    c_extension_frame: *mut c_void,
    match_scopes: [u64; 2],
    error: *mut c_void,
    yielding: bool,
    keyword_args: bool,
}

#[repr(C)]
struct FiberObject {
    base: crate::object::RObject,
    data: FiberData,
    // Thread#[] is fiber-local, but another thread can initialize this
    // slot while the owner has mutable access to its execution state.
    thread_storage: AtomicPtr<c_void>,
}

unsafe impl crate::object::ObjectType for FiberObject {
    const TYPE: core::ffi::c_int = FIBER;
}

// A Fiber's fields; aborts for anything else.
fn fiber_fields(fiber: *mut c_void) -> *mut FiberData {
    let Some(fiber) = crate::object::Gc::<FiberObject>::from_value(Value::from_bits(fiber as u64)) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*fiber.as_ptr()).data) }
}

const _: () = assert!(core::mem::offset_of!(FiberObject, data) == 48);

// Only the owner may use the lock-free path. A remote caller holds
// the collector lock while selecting another thread's current fiber.
pub(crate) fn thread_storage(fiber: *mut c_void, create: bool) -> RubyResult<*mut c_void> {
    let Some(fiber) = Gc::<FiberObject>::from_value(Value::from_bits(fiber as u64)) else { crate::abort() };
    let slot = unsafe { &(*fiber.as_ptr()).thread_storage };
    let hash = slot.load(Ordering::Acquire);
    if !hash.is_null() || !create {
        return Ok(hash);
    }
    let _lock = crate::gc::GcLock::new();
    let mut hash = slot.load(Ordering::Acquire);
    if hash.is_null() {
        hash = crate::hash_object::create_hash()?.to_bits() as *mut c_void;
        slot.store(hash, Ordering::Release);
    }
    core::hint::black_box(fiber);
    Ok(hash)
}

const RESUMED: u32 = 1;
const SUSPENDED: u32 = 2;

extern "C" {
    fn nat_fiber_coroutine_create(
        entry: unsafe extern "C" fn(*mut c_void),
        user_data: *mut c_void,
        stack_size: *mut usize,
        stack_start: *mut *mut c_void,
    ) -> *mut c_void;
    fn nat_fiber_coroutine_user_data(coroutine: *mut c_void) -> *mut c_void;
    fn nat_fiber_switch(from: *mut c_void, to: *mut c_void, terminated: bool);
    fn nat_fiber_context(coroutine: *mut c_void) -> *mut c_void;
    fn nat_fiber_coroutine_stack_bottom(coroutine: *mut c_void) -> *mut c_void;
    fn nat_fiber_scan_context(visitor: *mut c_void, context: *const c_void, fake_stack: *mut c_void);
    fn nat_rust_gc_unlock();
    fn nat_rust_thread_current_exception() -> *mut c_void;
    fn nat_rust_set_thread_current_exception(exception: *mut c_void);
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
        core::ptr::addr_of_mut!((*cell.cast::<FiberObject>()).thread_storage).write(AtomicPtr::new(core::ptr::null_mut()));
        fiber_fields(cell).write(FiberData {
            args_stack: ArrayStorage::empty(),
            block: None,
            attributes: FiberAttributes { storage: Value::from_bits(0), file: core::ptr::null(), line: 0, blocking: false },
            coroutine: core::ptr::null_mut(),
            start_of_stack: core::ptr::null_mut(),
            end_of_stack: core::ptr::null_mut(),
            thread: core::ptr::null_mut(),
            asan_fake_stack_start: core::ptr::null_mut(),
            asan_stack_base: core::ptr::null_mut(),
            asan_stack_size: 0,
            status: 0,
            args: ArrayStorage::empty(),
            previous_fiber: core::ptr::null_mut(),
            resuming: core::ptr::null_mut(),
            switch_from: core::ptr::null_mut(),
            context: core::ptr::null_mut(),
            current_exception: core::ptr::null_mut(),
            recursion: core::ptr::null_mut(),
            module_eval_scope: core::ptr::null_mut(),
            instance_eval_scope: core::ptr::null_mut(),
            missing_dispatch: core::ptr::null_mut(),
            c_extension_frame: core::ptr::null_mut(),
            match_scopes: [0; 2],
            error: core::ptr::null_mut(),
            yielding: false,
            keyword_args: false,
        });
    }
    Ok(cell)
}

/// Fiber.allocate.
pub(crate) fn construct_fiber(klass: Value) -> RubyResult<Value> {
    create_fiber(klass.to_bits() as *mut c_void).map(|fiber| Value::from_bits(fiber as u64))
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
        fields.status = RESUMED;
        fields.context = unsafe { nat_fiber_context(core::ptr::null_mut()) };
        fields.asan_fake_stack_start = fake_stack;
    });
    unsafe { nat_rust_set_current_arg_stack(core::ptr::addr_of_mut!((*fiber_fields(fiber)).args_stack).cast()) };
}

/// The ASan fake stack of the fiber, or null.
pub(crate) fn nat_rust_fiber_fake_stack(fiber: *mut c_void) -> *mut c_void {
    if fiber.is_null() {
        core::ptr::null_mut()
    } else {
        fiber_field(fiber, |fields| fields.asan_fake_stack_start)
    }
}

/// Marks what a fiber references, including its suspended stack.
///
/// # Safety
///
/// `fiber` is a live Fiber and `visitor` comes from the collector.
pub(crate) unsafe fn trace_fiber(fiber: *mut c_void, visitor: *mut c_void) {
    let fields = unsafe { &*fiber_fields(fiber) };
    let mut index = 0;
    while let Some(value) = fields.args.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, value) };
        index = index.wrapping_add(1);
    }
    let cells = [
        fields.previous_fiber,
        fields.resuming,
        fields.switch_from,
        fields.error,
        fields.current_exception,
        crate::gc::cell_ptr(fields.block),
        fields.thread,
        unsafe { (*fiber.cast::<FiberObject>()).thread_storage.load(Ordering::Relaxed) },
    ];
    let mut index = 0;
    while let Some(&cell) = cells.get(index) {
        unsafe { crate::nat_rust_visit_cell(visitor, cell) };
        index = index.wrapping_add(1);
    }
    unsafe { crate::nat_rust_visit_value(visitor, fields.attributes.storage) };
    unsafe { fields.args_stack.trace(visitor) };
    unsafe { crate::env::nat_rust_trace_fiber_match_scopes(fields.match_scopes.as_ptr().cast(), visitor) };
    // The running fiber's stack is its thread's stack, which the thread
    // scans; a finished fiber's stack holds nothing.
    if fields.status == SUSPENDED && crate::thread_object::thread_data(Value::from_bits(fields.thread as u64)).has_live_stack() {
        unsafe {
            nat_gc_scan_memory(visitor, fields.end_of_stack, fields.start_of_stack, fields.asan_fake_stack_start);
            nat_fiber_scan_context(visitor, fields.context, fields.asan_fake_stack_start);
        }
    }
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
    crate::thread_object::thread_data(crate::thread_object::current_thread_value()).fiber_scheduler()
}

/// Whether blocking operations should go through the fiber scheduler.
pub(crate) fn nat_rust_fiber_scheduler_is_relevant() -> bool {
    !fiber_field(crate::thread_object::current_fiber(), |fields| fields.attributes.blocking) && !nat_rust_fiber_scheduler().is_nil()
}

// Reads a Fiber's fields. `read` must not switch fibers or run Ruby code.
fn fiber_field<T>(fiber: *mut c_void, read: impl FnOnce(&FiberData) -> T) -> T {
    read(unsafe { &*fiber_fields(fiber) })
}

#[no_mangle]
extern "C" fn nat_rust_machine_stack_bottom() -> *mut c_void {
    let fiber = crate::thread_object::current_fiber();
    if !fiber.is_null() {
        let coroutine = fiber_field(fiber, |fields| fields.coroutine);
        if !coroutine.is_null() {
            return unsafe { nat_fiber_coroutine_stack_bottom(coroutine) };
        }
    }
    crate::thread_object::machine_stack_bottom()
}

// Changes a Fiber's fields, with the same rules as `fiber_field`.
fn update_fiber<R>(fiber: *mut c_void, change: impl FnOnce(&mut FiberData) -> R) -> R {
    change(unsafe { &mut *fiber_fields(fiber) })
}

// The current thread.
fn current_thread() -> crate::thread_object::ThreadRef {
    crate::thread_object::thread_data(crate::thread_object::current_thread_value())
}

fn current_main_fiber() -> *mut c_void {
    current_thread().main_fiber()
}

fn fiber_error<T>(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<T> {
    crate::errors::raise(env, c"FiberError", &[crate::errors::Part::Text(message)])
}

// The value a resume or yield returns: nil, the one value, or an Array.
fn transferred_value(fiber: *mut c_void) -> RubyResult<Value> {
    let values: alloc::vec::Vec<Value> =
        fiber_field(fiber, |fields| (0..fields.args.len()).filter_map(|index| fields.args.get(index)).collect());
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
    current_thread().set_current_fiber(fiber);
    current_thread().set_start_of_stack(start_of_stack);
    unsafe { nat_rust_set_current_arg_stack(core::ptr::addr_of_mut!((*fiber_fields(fiber)).args_stack).cast()) };
}

// Finish a switch before allowing the collector to observe the new stack.
fn finish_switch(to: *mut c_void) {
    let from = update_fiber(to, |fields| core::mem::replace(&mut fields.switch_from, core::ptr::null_mut()));
    let to_fake_stack = fiber_field(to, |fields| fields.asan_fake_stack_start);
    let from = fiber_fields(from);
    unsafe {
        nat_fiber_finish_switch(
            to_fake_stack,
            core::ptr::addr_of_mut!((*from).asan_stack_base),
            core::ptr::addr_of_mut!((*from).asan_stack_size),
        );
        update_fiber(to, |fields| fields.asan_fake_stack_start = nat_fiber_current_fake_stack());
        nat_rust_gc_unlock();
    }
}

enum SwitchReason<'a> {
    Arguments(crate::rust_method::MethodArgs<'a>),
    Terminate { value: Option<Value>, error: *mut c_void },
}

/// # Safety
///
/// The two live fiber handles must represent the running fiber and a
/// resumable destination on the same native thread.
unsafe fn switch(from: *mut c_void, to: *mut c_void, reason: SwitchReason<'_>) {
    let lock = crate::gc::GcLock::new();
    let mut end_of_stack = 0usize;
    let terminated = matches!(reason, SwitchReason::Terminate { .. });
    let from_coroutine = update_fiber(from, |fields| {
        fields.status = if terminated { STATUS_TERMINATED } else { SUSPENDED };
        fields.end_of_stack = core::ptr::addr_of_mut!(end_of_stack).cast();
        fields.current_exception = unsafe { nat_rust_thread_current_exception() };
        fields.coroutine
    });
    let (to_coroutine, stack_base, stack_size, to_exception) = update_fiber(to, |fields| {
        fields.switch_from = from;
        fields.status = RESUMED;
        fields.args.truncate(0);
        match reason {
            SwitchReason::Arguments(args) => {
                fields.keyword_args = args.native().is_some_and(|frame| frame.window().2);
                fields.error = core::ptr::null_mut();
                args.append_to(&mut fields.args);
            }
            SwitchReason::Terminate { value, error } => {
                fields.keyword_args = false;
                fields.error = error;
                if let Some(value) = value {
                    fields.args.push(value);
                }
            }
        }
        (fields.coroutine, fields.asan_stack_base, fields.asan_stack_size, fields.current_exception)
    });
    unsafe {
        nat_rust_set_thread_current_exception(to_exception);
    }
    make_current(to);

    let save =
        if terminated { core::ptr::null_mut() } else { unsafe { core::ptr::addr_of_mut!((*fiber_fields(from)).asan_fake_stack_start) } };
    // Both stacks belong to the same native thread. Hand the lock to the
    // incoming stack, which releases it in finish_switch.
    core::mem::forget(lock);
    unsafe {
        nat_fiber_start_switch(save, stack_base, stack_size);
        nat_fiber_switch(from_coroutine, to_coroutine, terminated);
    }
    finish_switch(from);
}

fn switch_with_args(
    env: crate::env::EnvRef,
    from: *mut c_void,
    to: *mut c_void,
    args: crate::rust_method::MethodArgs,
) -> RubyResult<Value> {
    unsafe { switch(from, to, SwitchReason::Arguments(args)) };
    let error = update_fiber(from, |fields| core::mem::replace(&mut fields.error, core::ptr::null_mut()));
    if !error.is_null() {
        return crate::env::raise_prepared(env, error as u64);
    }
    transferred_value(from)
}

// The values the block runs with, copied from the fiber's transfer slots.
fn copy_args(fiber: *mut c_void) -> RubyResult<crate::args::Args> {
    let (values, keyword_args) = fiber_field(fiber, |fields| {
        let values: alloc::vec::Vec<Value> = (0..fields.args.len()).filter_map(|index| fields.args.get(index)).collect();
        (values, fields.keyword_args)
    });
    crate::args::Args::push_values(&values, keyword_args)
}

/// Pushes the values in `storage` as a new argument frame.
pub(crate) fn push_storage(storage: &ArrayStorage) -> RubyResult<crate::args::Args> {
    crate::args::Args::push_values(storage.as_slice(), false)
}

/// The exception to report for an exit that reached the root of a fiber or
/// thread. A `return` can't leave it, since the method it targets is on
/// another stack, so it becomes `LocalJumpError: unexpected return`.
pub(crate) fn root_exit_exception(env: crate::env::EnvRef, exit: crate::RubyExit) -> u64 {
    let jump = match exit {
        crate::RubyExit::Exception(exception) => return exception,
        crate::RubyExit::Throw(jump) => jump,
    };
    let error = match crate::throw_catch_exception::throw_data(jump) {
        crate::throw_catch_exception::ThrowData::Jump { value, is_return, .. } => {
            crate::exception_object::local_jump_error(env, value, is_return)
        }
        crate::throw_catch_exception::ThrowData::Fatal { exception } => return exception.to_bits(),
        _ => crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"unexpected return")]),
    };
    match error {
        Err(crate::RubyExit::Exception(exception)) => exception,
        _ => crate::abort(),
    }
}

/// Runs the fiber's block on its own stack, then hands the result (or the
/// exception that ended it) to the return destination.
///
/// # Safety
///
/// Only minicoro calls this, once, on the new fiber's own stack, with a
/// `coroutine` whose user data is a live Fiber.
unsafe extern "C" fn fiber_entry(coroutine: *mut c_void) {
    let fiber = unsafe { nat_fiber_coroutine_user_data(coroutine) };
    finish_switch(fiber);

    // A fiber's backtrace ends at its root, as in Ruby: the resuming frame
    // lives on another stack and may be gone by the time this one runs.
    let mut env = crate::env::StackEnv::detached();
    let env = env.as_env();
    let outcome = (|| {
        let frame = copy_args(fiber)?;
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        let mut payload = 0;
        let status = {
            crate::block::nat_rust_run_block_checked(
                fiber_field(fiber, |fields| fields.block),
                env,
                &args,
                None,
                Value::NIL,
                false,
                &mut payload,
            )
        };
        crate::read_value_outcome(status, payload)
    })();
    let destination = take_resumer(fiber).unwrap_or_else(|| {
        // A transferred fiber has no immediate resumer. Follow the root's
        // resume chain to the fiber that is waiting for control to return.
        let mut destination = current_main_fiber();
        loop {
            let resumed = fiber_field(destination, |fields| fields.resuming);
            if resumed.is_null() {
                break destination;
            }
            destination = resumed;
        }
    });
    match outcome {
        Ok(value) => unsafe {
            switch(fiber, destination, SwitchReason::Terminate { value: Some(value), error: core::ptr::null_mut() });
        },
        Err(exit) => {
            let error = root_exit_exception(env, exit) as *mut c_void;
            unsafe { switch(fiber, destination, SwitchReason::Terminate { value: None, error }) };
        }
    }
    crate::abort();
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
    let mut stack_size = 0;
    let coroutine = unsafe { nat_fiber_coroutine_create(fiber_entry, fiber_cell, &mut stack_size, &mut stack_start) };
    if coroutine.is_null() {
        return fiber_error(env, b"can't alloc machine stack to fiber");
    }
    let sanitized = unsafe { nat_fiber_sanitized() } != 0;
    update_fiber(fiber_cell, |fields| {
        fields.coroutine = coroutine;
        fields.context = unsafe { nat_fiber_context(coroutine) };
        fields.start_of_stack = stack_start;
        fields.end_of_stack = stack_start.cast::<u8>().wrapping_sub(stack_size).cast();
        if sanitized {
            fields.asan_stack_base = stack_start.cast::<u8>().wrapping_sub(stack_size).cast();
            fields.asan_stack_size = stack_size;
        }
    });
    Ok(fiber)
}

// Only resume installs a return link, and only yield or termination removes it.
fn take_resumer(fiber: *mut c_void) -> Option<*mut c_void> {
    let previous = update_fiber(fiber, |fields| core::mem::replace(&mut fields.previous_fiber, core::ptr::null_mut()));
    if previous.is_null() {
        return None;
    }
    update_fiber(previous, |fields| fields.resuming = core::ptr::null_mut());
    Some(previous)
}

fn check_thread(env: crate::env::EnvRef, fiber: *mut c_void) -> RubyResult<()> {
    let owner = fiber_field(fiber, |fields| fields.thread);
    if owner != crate::thread_object::current_thread_value().to_bits() as *mut c_void {
        return fiber_error(env, b"fiber called across threads");
    }
    Ok(())
}

fn resume(env: crate::env::EnvRef, fiber: Value, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let fiber = fiber.to_bits() as *mut c_void;
    check_thread(env, fiber)?;
    let current = crate::thread_object::current_fiber();
    let (status, previous, resuming, yielding) =
        fiber_field(fiber, |fields| (fields.status, fields.previous_fiber, fields.resuming, fields.yielding));
    if status == STATUS_TERMINATED {
        return fiber_error(env, b"attempt to resume a terminated fiber");
    }
    if fiber == current {
        return fiber_error(env, b"attempt to resume the current fiber");
    }
    if !previous.is_null() {
        return fiber_error(env, b"attempt to resume a resumed fiber (double resume)");
    }
    if !resuming.is_null() {
        return fiber_error(env, b"attempt to resume a resuming fiber");
    }
    if status != 0 && !yielding {
        return fiber_error(env, b"attempt to resume a transferring fiber");
    }

    update_fiber(current, |fields| fields.resuming = fiber);
    update_fiber(fiber, |fields| {
        fields.previous_fiber = current;
        fields.yielding = false;
    });
    switch_with_args(env, current, fiber, args)
}

fn transfer(env: crate::env::EnvRef, fiber: Value, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let fiber = fiber.to_bits() as *mut c_void;
    check_thread(env, fiber)?;
    let (status, resuming, yielding) = fiber_field(fiber, |fields| (fields.status, fields.resuming, fields.yielding));
    if !resuming.is_null() {
        return fiber_error(env, b"attempt to transfer to a resuming fiber");
    }
    if yielding {
        return fiber_error(env, b"attempt to transfer to a yielding fiber");
    }
    if status == STATUS_TERMINATED {
        return fiber_error(env, b"dead fiber called");
    }

    let current = crate::thread_object::current_fiber();
    if fiber == current {
        return match args.len() {
            0 => Ok(Value::NIL),
            1 => Ok(args.get(0)),
            _ => args.with_native(|frame| frame.to_array(true)),
        };
    }
    switch_with_args(env, current, fiber, args)
}

fn fiber_yield(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let fiber = crate::thread_object::current_fiber();
    let Some(previous) = take_resumer(fiber) else {
        return fiber_error(env, b"attempt to yield on a not resumed fiber");
    };
    update_fiber(fiber, |fields| fields.yielding = true);
    switch_with_args(env, fiber, previous, args)
}

rust_method!(nat_rust_fiber_initialize, |env, fiber, _, keywords, block| initialize(env, fiber, keywords, block));
rust_method!(nat_rust_fiber_resume, |env, fiber, args, _, _| resume(env, fiber, args));
rust_method!(nat_rust_fiber_transfer, |env, fiber, args, _, _| transfer(env, fiber, args));
rust_method!(nat_rust_fiber_yield, |env, _, args, _, _| fiber_yield(env, args));
