use core::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
// Thread attributes, locals, interrupts (Thread#raise, #kill,
// handle_interrupt), wakeup, and sleep.

use alloc::boxed::Box;
use alloc::collections::VecDeque;

#[path = "thread/queue.rs"]
pub(crate) mod queue;

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    integer_methods::integer_error,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments, send_with_block, top_level_constant,
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_void};

// Shared with the native ThreadObject, which marks the name and variables
// for the collector.
#[repr(C)]
#[derive(Clone, Copy)]
struct ThreadAttributes {
    name: *mut c_void,
    variables: *mut c_void,
    file: *const c_char,
    line: usize,
    priority: i64,
    applied_priority: i8,
    abort_on_exception: bool,
    report_on_exception: bool,
}

const RUN: u8 = 0;
const SLEEP: u8 = 1;
const ABORTING: u8 = 2;
const DEAD: u8 = 3;
const DEAD_BY_EXCEPTION: u8 = 4;

extern "C" {
    fn strlen(text: *const c_char) -> usize;
    fn pthread_self() -> usize;
    fn nat_thread_adjust_priority(target: usize, delta: c_int) -> c_int;
}

fn attributes(thread: Value) -> ThreadAttributes {
    thread_data(thread).attributes.with_ref(|attributes| *attributes)
}

// Changes a Thread's attributes, under the GC lock. `change` must not
// allocate on the Ruby heap or run Ruby code.
fn update_attributes(thread: Value, change: impl FnOnce(&mut ThreadAttributes)) {
    thread_data(thread).attributes.with(change);
}

fn value(pointer: *mut c_void) -> Value {
    if pointer.is_null() {
        Value::NIL
    } else {
        Value::from_bits(pointer as u64)
    }
}

fn empty_array() -> RubyResult<Value> {
    Gc::<ArrayObject>::create(0).map(|(_, array)| array)
}

// Thread locals are keyed by Symbol; Strings convert.
fn local_key(env: crate::env::EnvRef, key: Value) -> RubyResult<Value> {
    let mut key = key;
    if crate::object::is_string(key) || crate::responds_to(env, key, c"to_str")? {
        let string = coerce_value(env, key, ValueConversion::String)?;
        key = send_with_arguments(env, string, c"to_sym", &[])?;
    }
    let symbol = top_level_constant(env, c"Symbol")?;
    if !send_with_arguments(env, key, c"is_a?", &[symbol])?.is_truthy() {
        let message = send_with_arguments(env, key, c"inspect", &[])?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" is not a symbol")?])?;
        let class = top_level_constant(env, c"TypeError")?;
        let exception = send_with_arguments(env, class, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    Ok(key)
}

fn assert_locals_mutable(env: crate::env::EnvRef, thread: Value) -> RubyResult<()> {
    if crate::object::value_is_frozen(thread) {
        return integer_error(env, c"FrozenError", c"can't modify frozen thread locals");
    }
    Ok(())
}

fn status_name(status: u8) -> &'static core::ffi::CStr {
    match status {
        RUN => c"run",
        SLEEP => c"sleep",
        ABORTING => c"aborting",
        _ => c"dead",
    }
}

fn thread_status(thread: Value) -> RubyResult<Value> {
    match nat_rust_thread_status(thread) {
        DEAD => Ok(Value::from_bool(false)),
        DEAD_BY_EXCEPTION => Ok(Value::NIL),
        status => crate::format_start(status_name(status)),
    }
}

// "#<Thread:0x... file:line status>".
fn thread_to_s(env: crate::env::EnvRef, thread: Value) -> RubyResult<Value> {
    let class = send_with_arguments(env, thread, c"class", &[])?;
    let output = crate::format_start(c"#<")?;
    let push = |part: Value| send_with_arguments(env, output, c"<<", &[part]).map(|_| ());
    push(send_with_arguments(env, class, c"inspect", &[])?)?;
    push(crate::format_start(c":0x")?)?;
    let id = send_with_arguments(env, thread, c"object_id", &[])?;
    push(send_with_arguments(env, id, c"to_s", &[Value::from_fixnum(16)])?)?;
    let state = attributes(thread);
    if !state.file.is_null() && state.line != 0 {
        let file = state.file;
        let line = state.line;
        push(crate::format_start(c" ")?)?;
        let length = unsafe { strlen(file) };
        let name = unsafe { crate::string_object::string_from_bytes(file.cast(), length, crate::string_object::utf8_encoding()) }?;
        push(name)?;
        push(crate::format_start(c":")?)?;
        push(send_with_arguments(env, Value::from_fixnum(line as i64), c"to_s", &[])?)?;
    }
    push(crate::format_start(c" ")?)?;
    push(crate::format_start(status_name(nat_rust_thread_status(thread)))?)?;
    push(crate::format_start(c">")?)?;
    let binary = top_level_constant(env, c"Encoding")?;
    let binary = send_with_arguments(env, binary, c"const_get", &[crate::value::intern_method_name(c"BINARY")?])?;
    send_with_arguments(env, output, c"force_encoding", &[binary])
}

fn set_name(env: crate::env::EnvRef, thread: Value, name: Value) -> RubyResult<Value> {
    if name.is_nil() {
        update_attributes(thread, |attributes| attributes.name = core::ptr::null_mut());
        return Ok(name);
    }
    let string = coerce_value(env, name, ValueConversion::String)?;
    if crate::string_object::with_string_bytes(string.to_bits() as *mut c_void, |bytes| bytes.contains(&0)) {
        return integer_error(env, c"ArgumentError", c"string contains null byte");
    }
    let copy = send_with_arguments(env, string, c"dup", &[])?;
    let copy = send_with_arguments(env, copy, c"freeze", &[])?;
    update_attributes(thread, |attributes| attributes.name = copy.to_bits() as *mut c_void);
    Ok(name)
}

fn set_priority(env: crate::env::EnvRef, thread: Value, priority: Value) -> RubyResult<Value> {
    let number = coerce_value(env, priority, ValueConversion::Integer)?;
    let Some(number) = number.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'long'");
    };
    let clamped = number.clamp(-3, 3);
    update_attributes(thread, |attributes| {
        attributes.priority = clamped;
        apply_priority(thread, attributes);
    });
    Ok(Value::from_fixnum(clamped))
}

// update_attributes holds the same GC lock the worker takes to mark itself
// dead before pthreads can recycle its handle. Keep failed hints out of the
// next delta, so returning to the previous priority cannot cause drift.
fn apply_priority(thread: Value, attributes: &mut ThreadAttributes) {
    let delta = attributes.priority as c_int - attributes.applied_priority as c_int;
    if delta == 0 {
        return;
    }
    let data = thread_data(thread);
    let target = data.native_thread_handle.load(Relaxed);
    if target != 0 && read_atomic(&data.status) != STATUS_DEAD && unsafe { nat_thread_adjust_priority(target, delta) } == 0 {
        attributes.applied_priority = attributes.priority as i8;
    }
}

fn thread_fetch(env: crate::env::EnvRef, thread: Value, args: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    let key = local_key(env, args.get(0))?;
    let mut hash = storage(thread, false)?;
    if hash.is_nil() {
        let class = top_level_constant(env, c"Hash")?;
        hash = send_with_arguments(env, class, c"new", &[])?;
    }
    if args.len() > 1 {
        send_with_block(env, hash, c"fetch", &[key, args.get(1)], block.cell())
    } else {
        send_with_block(env, hash, c"fetch", &[key], block.cell())
    }
}

rust_method!(nat_rust_thread_name, |_, thread, _, _, _| Ok(value(attributes(thread).name)));
rust_method!(nat_rust_thread_set_name, |env, thread, args, _, _| set_name(env, thread, args.get(0)));
rust_method!(nat_rust_thread_priority, |_, thread, _, _, _| Ok(Value::from_fixnum(attributes(thread).priority)));
rust_method!(nat_rust_thread_set_priority, |env, thread, args, _, _| set_priority(env, thread, args.get(0)));
rust_method!(nat_rust_thread_status_method, |_, thread, _, _, _| thread_status(thread));
rust_method!(nat_rust_thread_alive_p, |_, thread, _, _, _| {
    Ok(Value::from_bool(!matches!(nat_rust_thread_status(thread), DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_stop_p, |_, thread, _, _, _| {
    Ok(Value::from_bool(matches!(nat_rust_thread_status(thread), SLEEP | DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_to_s, |env, thread, _, _, _| thread_to_s(env, thread));
rust_method!(nat_rust_thread_abort_on_exception, |_, thread, _, _, _| { Ok(Value::from_bool(attributes(thread).abort_on_exception)) });
rust_method!(nat_rust_thread_set_abort_on_exception, |_, thread, args, _, _| {
    update_attributes(thread, |attributes| attributes.abort_on_exception = args.get(0).is_truthy());
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_report_on_exception, |_, thread, _, _, _| { Ok(Value::from_bool(attributes(thread).report_on_exception)) });
rust_method!(nat_rust_thread_set_report_on_exception, |_, thread, args, _, _| {
    update_attributes(thread, |attributes| attributes.report_on_exception = args.get(0).is_truthy());
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_variable_p, |env, thread, args, _, _| {
    let key = local_key(env, args.get(0))?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, variables, c"key?", &[key])
});
rust_method!(nat_rust_thread_variable_get, |env, thread, args, _, _| {
    let key = local_key(env, args.get(0))?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, variables, c"[]", &[key])
});
rust_method!(nat_rust_thread_variable_set, |env, thread, args, _, _| {
    assert_locals_mutable(env, thread)?;
    let key = local_key(env, args.get(0))?;
    let new_value = args.get(1);
    if attributes(thread).variables.is_null() {
        let class = top_level_constant(env, c"Hash")?;
        let hash = send_with_arguments(env, class, c"new", &[])?;
        update_attributes(thread, |attributes| attributes.variables = hash.to_bits() as *mut c_void);
    }
    let variables = value(attributes(thread).variables);
    if new_value.is_nil() {
        send_with_arguments(env, variables, c"delete", &[key])?;
        return Ok(new_value);
    }
    send_with_arguments(env, variables, c"[]=", &[key, new_value])?;
    Ok(new_value)
});
rust_method!(nat_rust_thread_variables, |env, thread, _, _, _| {
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return empty_array();
    }
    send_with_arguments(env, variables, c"keys", &[])
});
rust_method!(nat_rust_thread_local_get, |env, thread, args, _, _| {
    let key = local_key(env, args.get(0))?;
    let hash = storage(thread, false)?;
    if hash.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, hash, c"[]", &[key])
});
rust_method!(nat_rust_thread_local_set, |env, thread, args, _, _| {
    assert_locals_mutable(env, thread)?;
    let key = local_key(env, args.get(0))?;
    let hash = storage(thread, true)?;
    send_with_arguments(env, hash, c"[]=", &[key, args.get(1)])?;
    Ok(args.get(1))
});
rust_method!(nat_rust_thread_fetch, thread_fetch);
rust_method!(nat_rust_thread_key_p, |env, thread, args, _, _| {
    let key = local_key(env, args.get(0))?;
    let hash = storage(thread, false)?;
    if hash.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, hash, c"key?", &[key])
});
rust_method!(nat_rust_thread_keys, |env, thread, _, _, _| {
    let hash = storage(thread, false)?;
    if hash.is_nil() {
        return empty_array();
    }
    send_with_arguments(env, hash, c"keys", &[])
});

// A growable list of values in malloc'd memory. The native ThreadObject
// marks the values and frees the buffer.
#[repr(C)]
struct ValueList {
    data: *mut Value,
    length: usize,
    capacity: usize,
}

impl ValueList {
    fn get(&self, index: usize) -> Option<Value> {
        if index < self.length {
            Some(unsafe { self.data.wrapping_add(index).read() })
        } else {
            None
        }
    }

    fn last(&self) -> Option<Value> {
        self.get(self.length.wrapping_sub(1))
    }

    fn push(&mut self, value: Value) -> bool {
        if self.length == self.capacity {
            let capacity = if self.capacity == 0 { 4 } else { self.capacity.wrapping_mul(2) };
            let data = unsafe { realloc(self.data.cast(), capacity.wrapping_mul(8)) }.cast::<Value>();
            if data.is_null() {
                return false;
            }
            self.data = data;
            self.capacity = capacity;
        }
        unsafe { self.data.wrapping_add(self.length).write(value) };
        self.length = self.length.wrapping_add(1);
        true
    }

    fn remove(&mut self, index: usize) {
        let mut position = index;
        while position.wrapping_add(1) < self.length {
            unsafe { self.data.wrapping_add(position).write(self.data.wrapping_add(position.wrapping_add(1)).read()) };
            position = position.wrapping_add(1);
        }
        if index < self.length {
            self.length = self.length.wrapping_sub(1);
        }
    }
}

// Thread#raise and Thread.handle_interrupt state, shared with the native
// ThreadObject. `pending` and `masks` are guarded by `lock`; `wakeup` by
// `sleep_lock`. Take the two locks separately. Delivering an interrupt
// can call Ruby and wait for another mutex on this same sleep condition.
#[repr(C)]
struct QueuedInterrupts {
    pending: ValueList,
    masks: ValueList,
    delivering: Value,
}

#[repr(C)]
struct ThreadInterrupts {
    // Only reached under `lock` (see `with_queued`), or by the collector
    // while every other thread is suspended.
    queued: core::cell::UnsafeCell<QueuedInterrupts>,
    pending: AtomicBool,
    lock: *mut c_void,
    sleep_lock: *mut c_void,
    sleep_cond: *mut c_void,
    wakeup: core::sync::atomic::AtomicBool,
    // The callback and its data are valid while registered under sleep_lock.
    native_unblock: core::cell::UnsafeCell<Option<NativeUnblock>>,
    native_interrupt_generation: AtomicU64,
    mutex_wake: AtomicBool,
}

#[derive(Clone, Copy)]
struct NativeUnblock {
    function: unsafe extern "C" fn(*mut c_void),
    argument: *mut c_void,
}

#[no_mangle]
extern "C" fn nat_cext_interrupt_generation() -> u64 {
    thread_data(current_thread_value()).interrupts.native_interrupt_generation.load(Relaxed)
}

#[no_mangle]
extern "C" fn nat_cext_set_native_blocking(
    blocking: bool,
    function: Option<unsafe extern "C" fn(*mut c_void)>,
    argument: *mut c_void,
    generation: u64,
) {
    let thread = current_thread_value();
    let _locked = unsafe { Locked::new(interrupt_handles(thread).sleep_lock) };
    // Updating under the same lock as notify prevents another thread from
    // calling the unblock function after its stack argument has expired.
    unsafe { *thread_data(thread).interrupts.native_unblock.get() = function.map(|function| NativeUnblock { function, argument }) };
    // A raise may have queued an exception after the checkpoint but before
    // registration. In that case the notification must still reach the call.
    if let Some(function) = function {
        if nat_cext_interrupt_generation() != generation {
            unsafe { function(argument) };
        }
    }
    nat_rust_thread_set_sleeping(blocking);
}

// The locks and condition variable, fixed when the thread is created.
#[derive(Clone, Copy)]
struct InterruptHandles {
    lock: *mut c_void,
    sleep_lock: *mut c_void,
    sleep_cond: *mut c_void,
}

use crate::sys::Timespec;

#[cfg(target_os = "macos")]
const CLOCK_MONOTONIC: c_int = 6;
#[cfg(not(target_os = "macos"))]
const CLOCK_MONOTONIC: c_int = 1;
const CLOCK_REALTIME: c_int = 0;

extern "C" {
    fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
    fn nat_rust_thread_current() -> Value;
    fn pthread_mutex_lock(mutex: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(mutex: *mut c_void) -> c_int;
    fn pthread_cond_wait(cond: *mut c_void, mutex: *mut c_void) -> c_int;
    fn nat_thread_wait_for(cond: *mut c_void, mutex: *mut c_void, duration: *const Timespec) -> c_int;
    fn pthread_cond_signal(cond: *mut c_void) -> c_int;
    fn exit(status: c_int) -> !;
}

fn interrupt_handles(thread: Value) -> InterruptHandles {
    let interrupts = &thread_data(thread).interrupts;
    InterruptHandles { lock: interrupts.lock, sleep_lock: interrupts.sleep_lock, sleep_cond: interrupts.sleep_cond }
}

// Lends the thread's queued interrupts under `lock`. `use_queued` may run
// Ruby code, but must not reach this thread's queue again: the lock isn't
// recursive, so that would deadlock.
fn with_queued<R>(thread: Value, use_queued: impl FnOnce(&mut QueuedInterrupts) -> R) -> R {
    let _locked = unsafe { Locked::new(interrupt_handles(thread).lock) };
    let data = thread_data(thread);
    let queued = unsafe { &mut *data.interrupts.queued.get() };
    let result = use_queued(queued);
    // Publish under the queue lock so a consumer cannot clear a concurrent
    // raise or kill. Masked exceptions must keep the flag set.
    let pending = queued.pending.length != 0 || data.terminal_exception.load(Relaxed) != 0;
    data.interrupts.pending.store(pending, core::sync::atomic::Ordering::Release);
    result
}

fn store_wakeup(thread: Value, wakeup: bool) {
    thread_data(thread).interrupts.wakeup.store(wakeup, core::sync::atomic::Ordering::SeqCst);
}

fn wakeup_requested(thread: Value) -> bool {
    thread_data(thread).interrupts.wakeup.load(core::sync::atomic::Ordering::SeqCst)
}

struct Locked(*mut c_void);

impl Locked {
    /// # Safety
    ///
    /// `mutex` is an initialized pthread mutex that outlives the guard.
    unsafe fn new(mutex: *mut c_void) -> Self {
        unsafe { pthread_mutex_lock(mutex) };
        Locked(mutex)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        unsafe { pthread_mutex_unlock(self.0) };
    }
}

pub(crate) struct Sleeping;

impl Sleeping {
    pub(crate) fn start() -> Self {
        nat_rust_thread_set_sleeping(true);
        Sleeping
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        nat_rust_thread_set_sleeping(false);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Timing {
    Immediate,
    OnBlocking,
    Never,
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub(crate) enum Checkpoint {
    Blocking = 0,
    NonBlocking = 1,
}

fn timing_of(symbol: Value) -> RubyResult<Option<Timing>> {
    let is = |name: &core::ffi::CStr| crate::value::intern_method_name(name).map(|value| value.to_bits() == symbol.to_bits());
    if is(c"immediate")? {
        return Ok(Some(Timing::Immediate));
    }
    if is(c"on_blocking")? {
        return Ok(Some(Timing::OnBlocking));
    }
    if is(c"never")? {
        return Ok(Some(Timing::Never));
    }
    Ok(None)
}

// The innermost mask that lists the exception's class or one of its
// ancestors decides; the most specific ancestor in that mask wins, as with
// rescue. No match means :immediate. The caller holds the interrupt lock.
fn timing_for(env: crate::env::EnvRef, state: &QueuedInterrupts, exception: Value) -> RubyResult<Timing> {
    if state.masks.length == 0 {
        return Ok(Timing::Immediate);
    }
    let class = send_with_arguments(env, exception, c"class", &[])?;
    let ancestors = send_with_arguments(env, class, c"ancestors", &[])?;
    let count = Gc::<ArrayObject>::from_value(ancestors).map(|handle| handle.len()).unwrap_or(0);
    let mut mask_index = state.masks.length;
    while mask_index > 0 {
        mask_index = mask_index.wrapping_sub(1);
        let Some(mask) = state.masks.get(mask_index) else { continue };
        let mut ancestor_index = 0;
        while ancestor_index < count {
            let ancestor = Gc::<ArrayObject>::from_value(ancestors).and_then(|handle| handle.get(ancestor_index)).unwrap_or(Value::NIL);
            ancestor_index = ancestor_index.wrapping_add(1);
            if !send_with_arguments(env, mask, c"key?", &[ancestor])?.is_truthy() {
                continue;
            }
            let symbol = send_with_arguments(env, mask, c"[]", &[ancestor])?;
            return Ok(timing_of(symbol)?.unwrap_or(Timing::Immediate));
        }
    }
    Ok(Timing::Immediate)
}

fn raise_value<T>(env: crate::env::EnvRef, exception: Value) -> RubyResult<T> {
    crate::env::raise_exception(env, exception)?;
    crate::abort()
}

// Restores the thread's delivering exception when dropped.
struct Delivering {
    thread: Value,
    previous: Value,
}

impl Drop for Delivering {
    fn drop(&mut self) {
        let previous = self.previous;
        with_queued(self.thread, |queued| queued.delivering = previous);
    }
}

// Throws a parked ThreadKillError, or the first queued exception whose mask
// timing allows delivery at this checkpoint.
fn deliver_pending(env: crate::env::EnvRef, thread: Value, checkpoint: Checkpoint) -> RubyResult<()> {
    enum Next {
        Kill(Value),
        Deliver(Value, Value),
        Nothing,
    }
    let next = with_queued(thread, |queued| -> RubyResult<Next> {
        let terminal = thread_terminal_exception(thread);
        if !terminal.is_nil() && nat_rust_thread_is_kill_exception(terminal) {
            nat_rust_thread_set_terminal_exception(thread, Value::NIL);
            return Ok(Next::Kill(terminal));
        }
        let mut index = 0;
        while let Some(exception) = queued.pending.get(index) {
            let timing = timing_for(env, queued, exception)?;
            let deliverable = timing == Timing::Immediate || (checkpoint == Checkpoint::Blocking && timing == Timing::OnBlocking);
            if deliverable {
                let previous = queued.delivering;
                queued.delivering = exception;
                queued.pending.remove(index);
                return Ok(Next::Deliver(exception, previous));
            }
            index = index.wrapping_add(1);
        }
        Ok(Next::Nothing)
    })?;
    let (exception, previous) = match next {
        Next::Kill(terminal) => return raise_value(env, terminal),
        Next::Deliver(exception, previous) => (exception, previous),
        Next::Nothing => return Ok(()),
    };
    // Normalizing can run Ruby and reach another checkpoint; the exception
    // stays visible to Thread#kill until then.
    let _delivering = Delivering { thread, previous };
    if nat_rust_thread_is_kill_exception(exception) {
        return raise_value(env, exception);
    }
    let normalized = send_with_arguments(env, exception, c"exception", &[])?;
    let exception_class = top_level_constant(env, c"Exception")?;
    if !send_with_arguments(env, normalized, c"is_a?", &[exception_class])?.is_truthy() {
        return integer_error(env, c"TypeError", c"exception object expected");
    }
    raise_value(env, normalized)
}

fn notify(thread: Value, set_wakeup: bool) {
    let handles = interrupt_handles(thread);
    let _locked = unsafe { Locked::new(handles.sleep_lock) };
    if set_wakeup {
        store_wakeup(thread, true);
    }
    thread_data(thread).interrupts.native_interrupt_generation.fetch_add(1, Relaxed);
    if let Some(unblock) = unsafe { *thread_data(thread).interrupts.native_unblock.get() } {
        // The unblock function is native-only and must return promptly.
        unsafe { (unblock.function)(unblock.argument) };
    }
    unsafe { pthread_cond_signal(handles.sleep_cond) };
}

fn is_dead(thread: Value) -> bool {
    matches!(nat_rust_thread_status(thread), DEAD | DEAD_BY_EXCEPTION)
}

fn thread_raise(env: crate::env::EnvRef, thread: Value, args: MethodArgs) -> RubyResult<Value> {
    if is_dead(thread) {
        return Ok(Value::NIL);
    }
    let (exception, cause) =
        args.with_native(|frame| unsafe { crate::kernel_module::nat_rust_create_exception_for_raise(env, frame, core::ptr::null_mut()) })?;
    // Resolve the cause in the raising thread before passing the exception
    // to a checkpoint, which may run in a different thread.
    let cause = cause.unwrap_or_else(|| {
        let current = crate::env::current_exception(env);
        if current.is_null() {
            Value::NIL
        } else {
            Value::from_bits(current as u64)
        }
    });
    crate::exception_object::set_cause(exception, if cause.to_bits() == exception.to_bits() { Value::NIL } else { cause });
    if thread.to_bits() == current_thread_value().to_bits() {
        let immediate = with_queued(thread, |queued| -> RubyResult<bool> {
            let timing = timing_for(env, queued, exception)?;
            if timing != Timing::Immediate {
                queued.pending.push(exception);
            }
            Ok(timing == Timing::Immediate)
        })?;
        if immediate {
            return raise_value(env, exception);
        }
        return Ok(Value::NIL);
    }
    with_queued(thread, |queued| queued.pending.push(exception));
    notify(thread, false);
    wake_io(thread);
    Ok(Value::NIL)
}

fn thread_wakeup(env: crate::env::EnvRef, thread: Value) -> RubyResult<Value> {
    if is_dead(thread) {
        return integer_error(env, c"ThreadError", c"killed thread");
    }
    nat_rust_thread_wait_until_running(thread);
    notify(thread, true);
    Ok(thread)
}

fn thread_kill(env: crate::env::EnvRef, thread: Value) -> RubyResult<Value> {
    if nat_rust_thread_is_main(thread) {
        unsafe { exit(0) };
    }
    if is_dead(thread) {
        return Ok(thread);
    }
    nat_rust_thread_wait_until_running(thread);
    let exception = nat_rust_thread_kill_exception(env);
    let current = thread.to_bits() == current_thread_value().to_bits();
    let proceed = with_queued(thread, |queued| {
        if is_dead(thread) || (!current && !thread_terminal_exception(thread).is_nil()) {
            return false;
        }
        nat_rust_thread_set_aborting(thread);
        // The thread is dying, so queued raises are dropped; the latest one
        // becomes the cause for diagnostics.
        if let Some(last) = queued.pending.last() {
            nat_rust_exception_set_cause(exception, last);
            queued.pending.length = 0;
        } else if queued.delivering.to_bits() != 0 && !queued.delivering.is_nil() {
            nat_rust_exception_set_cause(exception, queued.delivering);
        }
        if !current {
            // Publish the kill before a checkpoint can observe the empty queue.
            nat_rust_thread_set_terminal_exception(thread, exception);
        }
        true
    });
    if !proceed {
        return Ok(thread);
    }
    if current {
        return raise_value(env, exception);
    }
    notify(thread, true);
    wake_io(thread);
    Ok(thread)
}

fn pending_interrupt(env: crate::env::EnvRef, thread: Value, class: Option<Value>) -> RubyResult<bool> {
    with_queued(thread, |queued| {
        if queued.pending.length == 0 {
            return Ok(false);
        }
        let Some(class) = class else { return Ok(true) };
        let module = top_level_constant(env, c"Module")?;
        if !send_with_arguments(env, class, c"is_a?", &[module])?.is_truthy() {
            return integer_error(env, c"TypeError", c"class or module required");
        }
        let mut index = 0;
        while let Some(exception) = queued.pending.get(index) {
            if send_with_arguments(env, exception, c"is_a?", &[class])?.is_truthy() {
                return Ok(true);
            }
            index = index.wrapping_add(1);
        }
        Ok(false)
    })
}

// Validates the whole mask before pushing a frozen copy, so a bad mask never
// leaves a partial frame behind.
fn push_interrupt_mask(env: crate::env::EnvRef, mask: Value) -> RubyResult<Value> {
    let mask = coerce_value(env, mask, ValueConversion::Hash)?;
    let values = send_with_arguments(env, mask, c"values", &[])?;
    let count = Gc::<ArrayObject>::from_value(values).map(|handle| handle.len()).unwrap_or(0);
    let symbol = top_level_constant(env, c"Symbol")?;
    let mut index = 0;
    while index < count {
        let value = Gc::<ArrayObject>::from_value(values).and_then(|handle| handle.get(index)).unwrap_or(Value::NIL);
        index = index.wrapping_add(1);
        let valid = send_with_arguments(env, value, c"is_a?", &[symbol])?.is_truthy() && timing_of(value)?.is_some();
        if !valid {
            return integer_error(env, c"ArgumentError", c"unknown mask signature");
        }
    }
    let hash = top_level_constant(env, c"Hash")?;
    let copy = send_with_arguments(env, hash, c"[]", &[mask])?;
    let copy = send_with_arguments(env, copy, c"freeze", &[])?;
    with_queued(current_thread_value(), |queued| queued.masks.push(copy));
    Ok(Value::NIL)
}

// Popping a :never frame can make queued exceptions deliverable.
fn pop_interrupt_mask(env: crate::env::EnvRef) -> RubyResult<Value> {
    let thread = current_thread_value();
    let popped = with_queued(thread, |queued| {
        if queued.masks.length == 0 {
            return false;
        }
        queued.masks.length = queued.masks.length.wrapping_sub(1);
        true
    });
    if !popped {
        return Ok(Value::NIL);
    }
    deliver_pending(env, thread, Checkpoint::Blocking)?;
    Ok(Value::NIL)
}

fn monotonic_now() -> Timespec {
    crate::sys::clock_gettime(CLOCK_MONOTONIC).unwrap_or_default()
}

/// # Safety
/// Both handles are live and the caller holds the condition's mutex.
unsafe fn wait_on_condition(condition: *mut c_void, mutex: *mut c_void, timeout: f64) -> bool {
    if timeout < 0.0 {
        unsafe { pthread_cond_wait(condition, mutex) };
        return true;
    }

    let seconds = timeout as i64;
    let duration = Timespec { seconds, nanoseconds: ((timeout - seconds as f64) * 1_000_000_000.0) as core::ffi::c_long };
    unsafe { nat_thread_wait_for(condition, mutex, &duration) == 0 }
}

fn wait_for_wakeup(handles: InterruptHandles, timeout: f64) -> bool {
    let _sleeping = Sleeping::start();
    unsafe { wait_on_condition(handles.sleep_cond, handles.sleep_lock, timeout) }
}

// Waits until woken, interrupted, or the timeout expires. Check the
// generation under the sleep lock to catch notifications during delivery.
fn wait_for_thread(env: crate::env::EnvRef, thread: Value, timeout: f64) -> RubyResult<bool> {
    let begin = monotonic_now();
    let handles = interrupt_handles(thread);
    let mut remaining = timeout;
    let woken = loop {
        crate::signal_module::deliver_pending(env)?;
        let generation = nat_cext_interrupt_generation();
        deliver_pending(env, thread, Checkpoint::Blocking)?;
        // A signal handler may only wake the select pipe. Poll for pending
        // signals while the main thread is waiting on its condition variable.
        let poll_signals = is_main_thread(thread) && crate::signal_module::watching_signals();
        let sliced_wait = poll_signals && (remaining < 0.0 || remaining > 0.025);
        {
            let _locked = unsafe { Locked::new(handles.sleep_lock) };
            let requested = wakeup_requested(thread);
            if requested || generation == nat_cext_interrupt_generation() {
                let woken = requested || wait_for_wakeup(handles, if sliced_wait { 0.025 } else { remaining });
                if woken || !sliced_wait {
                    store_wakeup(thread, false);
                    break woken;
                }
            }
        }
        if timeout >= 0.0 {
            let now = monotonic_now();
            let seconds = now.seconds.wrapping_sub(begin.seconds);
            let nanoseconds = now.nanoseconds.wrapping_sub(begin.nanoseconds);
            remaining = timeout - seconds as f64 - nanoseconds as f64 / 1_000_000_000.0;
            if remaining <= 0.0 {
                break false;
            }
        }
    };
    crate::signal_module::deliver_pending(env)?;
    deliver_pending(env, thread, Checkpoint::Blocking)?;
    Ok(woken)
}

// Sleeps the current thread and returns the whole seconds slept.
pub(crate) fn sleep(env: crate::env::EnvRef, timeout: f64) -> RubyResult<Value> {
    let begin = monotonic_now();
    let thread = current_thread_value();
    store_wakeup(thread, false);
    wait_for_thread(env, thread, timeout)?;
    let end = monotonic_now();
    let mut elapsed = end.seconds.wrapping_sub(begin.seconds);
    if end.nanoseconds < begin.nanoseconds {
        elapsed = elapsed.wrapping_sub(1);
    }
    Ok(Value::from_fixnum(elapsed))
}

rust_method!(nat_rust_thread_raise, |env, thread, args, _, _| thread_raise(env, thread, args));
rust_method!(nat_rust_thread_kill, |env, thread, _, _, _| thread_kill(env, thread));
rust_method!(nat_rust_thread_wakeup, |env, thread, _, _, _| thread_wakeup(env, thread));
rust_method!(nat_rust_thread_run, |env, thread, _, _, _| thread_wakeup(env, thread).map(|_| Value::NIL));
rust_method!(nat_rust_thread_pending_interrupt_p, |env, thread, args, _, _| {
    let class = if args.len() > 0 { Some(args.get(0)) } else { None };
    pending_interrupt(env, thread, class).map(Value::from_bool)
});
rust_method!(nat_rust_thread_exit, |env, _, _, _, _| thread_kill(env, current_thread_value()));
rust_method!(nat_rust_thread_class_kill, |env, _, args, _, _| {
    let thread = args.get(0);
    if !crate::object::is_thread(thread) {
        let message = crate::format_start(c"wrong argument type ")?;
        let class = send_with_arguments(env, thread, c"class", &[])?;
        send_with_arguments(env, message, c"<<", &[send_with_arguments(env, class, c"inspect", &[])?])?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected VM/thread)")?])?;
        let error = top_level_constant(env, c"TypeError")?;
        let exception = send_with_arguments(env, error, c"new", &[message])?;
        return raise_value(env, exception);
    }
    thread_kill(env, thread)
});
rust_method!(nat_rust_thread_pass, |env, _, _, _, _| {
    nat_rust_thread_deliver_pending(env, Checkpoint::NonBlocking)?;
    crate::sys::sched_yield();
    Ok(Value::NIL)
});

crate::rust_call::rust_call!(nat_rust_thread_push_interrupt_mask, |env, _, args| push_interrupt_mask(env, args.get(0)));
crate::rust_call::rust_call!(nat_rust_thread_pop_interrupt_mask, |env, _, _| pop_interrupt_mask(env));
crate::rust_call::rust_call!(nat_rust_thread_deliver_blocking_pending, |env, _, _| {
    deliver_pending(env, current_thread_value(), Checkpoint::Blocking).map(|_| Value::NIL)
});

// Only this thread mutates its held mutex list during normal execution.
// Defer Ruby callbacks that could attempt to acquire the same mutex.
pub(crate) fn can_run_finalizers() -> bool {
    let thread = current_thread_value();
    is_main_thread(thread) && unsafe { crate::gc::nat_rust_gc_lock_held() == 0 && (*thread_data(thread).mutexes.get()).len() == 0 }
}

/// Delivers the current thread's pending interrupts for native checkpoints.
pub(crate) fn nat_rust_thread_deliver_pending(env: crate::env::EnvRef, checkpoint: Checkpoint) -> RubyResult<Value> {
    if checkpoint == Checkpoint::NonBlocking {
        crate::finalizer::checkpoint(env);
    }
    crate::signal_module::deliver_pending(env)?;
    let thread = current_thread_value();
    if thread_data(thread).interrupts.pending.load(core::sync::atomic::Ordering::Acquire) {
        deliver_pending(env, thread, checkpoint)?;
    }
    Ok(Value::NIL)
}

// Other threads check ownership without the GC lock, including after
// a failed trylock. Publish the owner last and clear it before unlocking.
#[repr(C)]
struct MutexObject {
    base: crate::object::RObject,
    owner: AtomicU64,
    fiber: AtomicU64,
    access: crate::gc::StorageLock,
    waiters: core::cell::UnsafeCell<VecDeque<Value>>,
}

unsafe impl crate::object::ObjectType for MutexObject {
    const TYPE: c_int = THREAD_MUTEX;
}

// A Mutex; aborts for anything else.
fn mutex_object(mutex: Value) -> crate::object::Gc<MutexObject> {
    crate::object::Gc::<MutexObject>::from_value(mutex).unwrap_or_else(|| crate::abort())
}

impl Gc<MutexObject> {
    // A leaf edit excludes other mutators on this mutex and keeps the GC
    // from scanning the current thread's held list during the update.
    fn edit<R>(self, f: impl FnOnce(&mut VecDeque<Value>, &mut crate::array_storage::ArrayStorage) -> R) -> R {
        let access = unsafe { &(*self.as_ptr()).access };
        let result = access.with_leaf(|| {
            let current = thread_data(current_thread_value());
            // Only the owning thread mutates its list. No nested locks,
            // Ruby callbacks or GC allocations are permitted here.
            unsafe { f(&mut *(*self.as_ptr()).waiters.get(), &mut *current.mutexes.get()) }
        });
        core::hint::black_box(self);
        result
    }

    // Register and check ownership under the same guard as release.
    fn acquire(self, enqueue: bool) -> bool {
        self.edit(|waiters, held| {
            let current = current_thread_value();
            if self.owner().to_bits() != 0 {
                if enqueue {
                    waiters.push_back(current);
                }
                return false;
            }
            held.push(self.value());
            self.set_owner(current, nat_rust_fiber_current());
            true
        })
    }

    fn owner(self) -> Value {
        Value::from_bits(unsafe { (*self.as_ptr()).owner.load(core::sync::atomic::Ordering::Acquire) })
    }

    fn fiber(self) -> Value {
        Value::from_bits(unsafe { (*self.as_ptr()).fiber.load(Relaxed) })
    }

    fn set_owner(self, thread: Value, fiber: Value) {
        unsafe {
            (*self.as_ptr()).fiber.store(fiber.to_bits(), Relaxed);
            (*self.as_ptr()).owner.store(thread.to_bits(), core::sync::atomic::Ordering::Release);
        }
    }
}

const THREAD_MUTEX: c_int = 37;

/// Thread::Mutex.allocate.
pub(crate) fn construct_mutex(klass: Value) -> RubyResult<Value> {
    Gc::<MutexObject>::allocate_initialized(klass, |mutex| unsafe {
        core::ptr::addr_of_mut!((*mutex.as_ptr()).owner).write(AtomicU64::new(0));
        core::ptr::addr_of_mut!((*mutex.as_ptr()).fiber).write(AtomicU64::new(0));
        core::ptr::addr_of_mut!((*mutex.as_ptr()).access).write(crate::gc::StorageLock::new());
        core::ptr::addr_of_mut!((*mutex.as_ptr()).waiters).write(core::cell::UnsafeCell::new(VecDeque::new()));
    })
    .map(|mutex| mutex.value())
}

/// # Safety
///
/// `object` is a live Thread::Mutex cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_mutex_payload(object: *const c_void, visitor: *mut c_void) {
    let mutex = mutex_object(Value::from_bits(object as u64));
    unsafe { crate::nat_rust_visit_value(visitor, mutex.owner()) };
    unsafe { crate::nat_rust_visit_value(visitor, mutex.fiber()) };
    for &thread in unsafe { &*(*mutex.as_ptr()).waiters.get() } {
        unsafe { crate::nat_rust_visit_value(visitor, thread) };
    }
}

/// # Safety
/// The collector is reclaiming this unreachable mutex exactly once.
pub(crate) unsafe fn drop_mutex_payload(object: *mut c_void) {
    unsafe { core::ptr::drop_in_place(core::ptr::addr_of_mut!((*object.cast::<MutexObject>()).waiters)) };
}

fn signal_mutex_waiter(waiter: Option<Value>) {
    if let Some(thread) = waiter {
        let handles = interrupt_handles(thread);
        let _lock = unsafe { Locked::new(handles.sleep_lock) };
        if thread_data(thread).interrupts.mutex_wake.load(core::sync::atomic::Ordering::Acquire) {
            unsafe { pthread_cond_signal(handles.sleep_cond) };
        }
        drop(_lock);
        core::hint::black_box(thread);
    }
}

// Publish under the mutex guard. Signal only after dropping that guard.
fn next_mutex_waiter(waiters: &mut VecDeque<Value>) -> Option<Value> {
    while let Some(thread) = waiters.pop_front() {
        if !is_dead(thread) {
            thread_data(thread).interrupts.mutex_wake.store(true, core::sync::atomic::Ordering::Release);
            return Some(thread);
        }
    }
    None
}

fn release(mutex: Value) {
    let object = mutex_object(mutex);
    let waiter = object.edit(|waiters, held| {
        held.retain(|existing| existing.to_bits() != mutex.to_bits());
        object.set_owner(Value::from_bits(0), Value::from_bits(0));
        next_mutex_waiter(waiters)
    });
    signal_mutex_waiter(waiter);
}

/// Sleeps for 0.1ms, for loops that wait on another thread.
pub(crate) fn pause_briefly() {
    crate::sys::nanosleep(&Timespec { seconds: 0, nanoseconds: 100_000 });
}

fn try_lock(mutex: Value) -> bool {
    !is_locked(mutex) && mutex_object(mutex).acquire(false)
}

fn is_locked(mutex: Value) -> bool {
    mutex_object(mutex).owner().to_bits() != 0
}

fn is_owned(mutex: Value) -> bool {
    let object = mutex_object(mutex);
    object.owner().to_bits() == current_thread_value().to_bits() && object.fiber().to_bits() == nat_rust_fiber_current().to_bits()
}

// Reacquiring after Mutex#sleep is uninterruptible, since an exception
// may already be unwinding. No Ruby code runs while a waiter is linked.
fn lock_mutex(env: Option<crate::env::EnvRef>, mutex: Value) -> RubyResult<Value> {
    if try_lock(mutex) {
        return Ok(mutex);
    }
    let current = current_thread_value();
    let object = mutex_object(mutex);
    if let Some(env) = env {
        if object.owner().to_bits() == current.to_bits() {
            return integer_error(env, c"ThreadError", c"deadlock; recursive locking");
        }
    }
    let handles = interrupt_handles(current);
    let wake = &thread_data(current).interrupts.mutex_wake;
    loop {
        let generation = nat_cext_interrupt_generation();
        if let Some(env) = env {
            if let Err(error) = deliver_pending(env, current, Checkpoint::Blocking) {
                // If interruption consumed an unlock, pass it to the next waiter.
                let next = object.edit(|waiters, _| if !is_locked(mutex) { next_mutex_waiter(waiters) } else { None });
                signal_mutex_waiter(next);
                return Err(error);
            }
        }
        if object.acquire(true) {
            return Ok(mutex);
        }
        {
            let _sleeping = Sleeping::start();
            let _lock = unsafe { Locked::new(handles.sleep_lock) };
            if !wake.load(core::sync::atomic::Ordering::Acquire) && generation == nat_cext_interrupt_generation() {
                unsafe { pthread_cond_wait(handles.sleep_cond, handles.sleep_lock) };
            }
        }
        // An interrupt or spurious wake may have left the waiter linked.
        if !wake.load(core::sync::atomic::Ordering::Acquire) {
            object.edit(|queue, _| queue.retain(|t| t.to_bits() != current.to_bits()));
        }
        wake.store(false, Relaxed);
    }
}

fn unlock_mutex(env: crate::env::EnvRef, mutex: Value) -> RubyResult<Value> {
    let owner = mutex_object(mutex).owner();
    if owner.to_bits() == 0 {
        return integer_error(env, c"ThreadError", c"Attempt to unlock a mutex which is not locked");
    }
    if owner.to_bits() != current_thread_value().to_bits() {
        return integer_error(env, c"ThreadError", c"Attempt to unlock a mutex which is locked by another thread/fiber");
    }
    release(mutex);
    Ok(mutex)
}

// Reacquires the mutex on every exit from Mutex#sleep, including an
// exception unwinding through it.
struct Reacquire(Value);

impl Drop for Reacquire {
    fn drop(&mut self) {
        if !is_owned(self.0) {
            let _ = lock_mutex(None, self.0);
        }
    }
}

fn mutex_sleep(env: crate::env::EnvRef, mutex: Value, timeout: Option<Value>) -> RubyResult<Value> {
    let seconds = match timeout.filter(|timeout| !timeout.is_nil()) {
        Some(timeout) => {
            let numeric = top_level_constant(env, c"Numeric")?;
            if send_with_arguments(env, timeout, c"is_a?", &[numeric])?.is_truthy()
                && send_with_arguments(env, timeout, c"negative?", &[])?.is_truthy()
            {
                return integer_error(env, c"ArgumentError", c"time interval must not be negative");
            }
            let whole = coerce_value(env, timeout, ValueConversion::Integer)?.as_fixnum().unwrap_or(i64::MAX);
            if whole < 0 {
                return integer_error(env, c"ArgumentError", c"timeout must be positive");
            }
            let float = top_level_constant(env, c"Float")?;
            if send_with_arguments(env, timeout, c"is_a?", &[float])?.is_truthy() {
                crate::numeric_double(env, timeout)?
            } else {
                whole as f64
            }
        }
        None => -1.0,
    };
    let thread = current_thread_value();
    store_wakeup(thread, false);
    unlock_mutex(env, mutex)?;
    let reacquire = Reacquire(mutex);
    let begin = crate::sys::clock_gettime(CLOCK_REALTIME).unwrap_or_default().seconds;
    let woken = wait_for_thread(env, thread, seconds)?;
    drop(reacquire);
    deliver_pending(env, thread, Checkpoint::Blocking)?;
    if !woken {
        return Ok(Value::NIL);
    }
    let end = crate::sys::clock_gettime(CLOCK_REALTIME).unwrap_or_default().seconds;
    Ok(Value::from_fixnum(end.wrapping_sub(begin)))
}

// Releases the mutex when Mutex#synchronize's block finishes or unwinds.
struct Unlock {
    env: crate::env::EnvRef,
    mutex: Value,
}

impl Drop for Unlock {
    fn drop(&mut self) {
        if is_owned(self.mutex) {
            let _ = unlock_mutex(self.env, self.mutex);
        }
    }
}

pub(crate) fn with_mutex(env: crate::env::EnvRef, mutex: Value, body: impl FnOnce() -> RubyResult<Value>) -> RubyResult<Value> {
    if crate::object::type_of(mutex) != THREAD_MUTEX {
        return integer_error(env, c"TypeError", c"expected Mutex");
    }
    lock_mutex(Some(env), mutex)?;
    let _unlock = Unlock { env, mutex };
    body()
}

fn synchronize(env: crate::env::EnvRef, mutex: Value, block: crate::Block<'_>) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"ThreadError", c"must be called with a block");
    }
    with_mutex(env, mutex, || {
        // A Thread#raise that landed outside any blocking call surfaces here.
        deliver_pending(env, current_thread_value(), Checkpoint::NonBlocking)?;
        block.run(&[])
    })
}

rust_method!(nat_rust_mutex_lock, |env, mutex, _, _, _| lock_mutex(Some(env), mutex));
rust_method!(nat_rust_mutex_locked_p, |_, mutex, _, _, _| Ok(Value::from_bool(is_locked(mutex))));
rust_method!(nat_rust_mutex_owned_p, |_, mutex, _, _, _| Ok(Value::from_bool(is_owned(mutex))));
rust_method!(nat_rust_mutex_sleep, |env, mutex, args, _, _| {
    mutex_sleep(env, mutex, if args.len() > 0 { Some(args.get(0)) } else { None })
});
rust_method!(nat_rust_mutex_synchronize, |env, mutex, _, _, block| synchronize(env, mutex, block));
rust_method!(nat_rust_mutex_try_lock, |_, mutex, _, _, _| Ok(Value::from_bool(try_lock(mutex))));
rust_method!(nat_rust_mutex_unlock_method, |env, mutex, _, _, _| unlock_mutex(env, mutex));

// Thread.abort_on_exception and Thread.report_on_exception, the defaults for
// new threads.
static GLOBAL_ABORT_ON_EXCEPTION: AtomicBool = AtomicBool::new(false);
static DEFAULT_REPORT_ON_EXCEPTION: AtomicBool = AtomicBool::new(true);

pub(crate) fn nat_rust_thread_global_abort_on_exception() -> bool {
    GLOBAL_ABORT_ON_EXCEPTION.load(core::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn nat_rust_thread_default_report_on_exception() -> bool {
    DEFAULT_REPORT_ON_EXCEPTION.load(core::sync::atomic::Ordering::Relaxed)
}

// A spurious wakeup or a masked interrupt must not restart the timeout.
pub(crate) struct Deadline {
    start: Timespec,
    timeout: f64,
}

impl Deadline {
    pub(crate) fn new(timeout: f64) -> Self {
        Self { start: monotonic_now(), timeout }
    }

    pub(crate) fn remaining(&self) -> f64 {
        let now = monotonic_now();
        let seconds = now.seconds.wrapping_sub(self.start.seconds);
        let nanos = now.nanoseconds.wrapping_sub(self.start.nanoseconds);
        self.timeout - seconds as f64 - nanos as f64 / 1_000_000_000.0
    }
}

fn thread_join(env: crate::env::EnvRef, thread: Value, timeout: Value) -> RubyResult<Value> {
    if thread.to_bits() == current_thread_value().to_bits() {
        return integer_error(env, c"ThreadError", c"Target thread must not be current thread");
    }
    if nat_rust_thread_is_main(thread) {
        return integer_error(env, c"ThreadError", c"Target thread must not be main thread");
    }
    let deadline = if timeout.is_nil() {
        None
    } else {
        if crate::object::is_string(timeout) {
            return integer_error(env, c"TypeError", c"no implicit conversion to float from string");
        }
        Some(Deadline::new(crate::numeric_double(env, timeout)?))
    };
    let current = current_thread_value();
    while !is_dead(thread) {
        let remaining = deadline.as_ref().map_or(f64::INFINITY, Deadline::remaining);
        if remaining <= 0.0 || remaining.is_nan() {
            return Ok(Value::NIL);
        }
        crate::signal_module::deliver_pending(env)?;
        let generation = nat_cext_interrupt_generation();
        deliver_pending(env, current, Checkpoint::Blocking)?;
        // Signal handlers wake the main thread's pipe, not its condition.
        let wait = if is_main_thread(current) && crate::signal_module::watching_signals() {
            remaining.min(0.025)
        } else if remaining.is_infinite() {
            -1.0
        } else {
            // Bound the native timespec even for very large Ruby timeouts.
            remaining.min(86_400.0)
        };
        wait_for_exit(thread, generation, wait);
        crate::signal_module::deliver_pending(env)?;
        deliver_pending(env, current, Checkpoint::Blocking)?;
    }
    let terminal = crate::thread_object::thread_terminal_exception(thread);
    if !terminal.is_nil() {
        return raise_value(env, terminal);
    }
    Ok(thread)
}

fn wait_for_exit(thread: Value, generation: u64, timeout: f64) {
    let target = thread_data(thread);
    let platform = target.platform;
    let current = thread_data(current_thread_value());
    nat_cext_set_native_blocking(true, Some(nat_thread_platform_wake_joiners), platform, generation);
    {
        // Both exit and interrupt signal under this mutex. Recheck after
        // registration to cover either event arriving before we sleep.
        // Never take the GC or sleep lock while holding the join mutex.
        let mutex = unsafe { nat_thread_platform_join_mutex(platform) };
        let _locked = unsafe { Locked::new(mutex) };
        if read_atomic(&target.status) != STATUS_DEAD && current.interrupts.native_interrupt_generation.load(Relaxed) == generation {
            unsafe { wait_on_condition(nat_thread_platform_join_cond(platform), mutex, timeout) };
        }
    }
    nat_cext_set_native_blocking(false, None, core::ptr::null_mut(), 0);
    core::hint::black_box(thread);
}

rust_method!(nat_rust_thread_global_abort_on_exception_method, |_, _, _, _, _| {
    Ok(Value::from_bool(nat_rust_thread_global_abort_on_exception()))
});
rust_method!(nat_rust_thread_set_global_abort_on_exception, |_, _, args, _, _| {
    GLOBAL_ABORT_ON_EXCEPTION.store(args.get(0).is_truthy(), core::sync::atomic::Ordering::Relaxed);
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_default_report_on_exception_method, |_, _, _, _, _| {
    Ok(Value::from_bool(nat_rust_thread_default_report_on_exception()))
});
rust_method!(nat_rust_thread_set_default_report_on_exception, |_, _, args, _, _| {
    DEFAULT_REPORT_ON_EXCEPTION.store(args.get(0).is_truthy(), core::sync::atomic::Ordering::Relaxed);
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_current_method, |_, _, _, _, _| Ok(current_thread_value()));
rust_method!(nat_rust_thread_main_method, |_, _, _, _, _| Ok(nat_rust_thread_main()));
rust_method!(nat_rust_thread_stop, |env, _, _, _, _| sleep(env, -1.0).map(|_| Value::NIL));
rust_method!(nat_rust_thread_join, |env, thread, args, _, _| thread_join(env, thread, args.get(0)));
rust_method!(nat_rust_thread_value_method, |env, thread, _, _, _| {
    thread_join(env, thread, Value::NIL)?;
    Ok(nat_rust_thread_value(thread))
});

crate::rust_method::rust_method!(nat_rust_thread_list, |_, _, _, _, _| live_threads(None));

// Derive group membership from the live registry. A long-lived ThreadGroup
// must not keep every finished worker and its native stack alive.
pub(crate) fn live_threads(group: Option<Value>) -> RubyResult<Value> {
    let (handle, result) = Gc::<ArrayObject>::create(0)?;
    let _lock = crate::gc::GcLock::new();
    for thread in thread_list_snapshot() {
        if group.is_some_and(|group| thread_data(thread).group() != group.to_bits() as *mut c_void) {
            continue;
        }
        if !is_dead(thread) {
            handle.push(thread);
        }
    }
    Ok(result)
}

pub(crate) fn thread_terminal_exception(thread: Value) -> Value {
    let exception = thread_data(thread).terminal_exception.load(core::sync::atomic::Ordering::SeqCst);
    if exception == 0 {
        Value::NIL
    } else {
        Value::from_bits(exception)
    }
}

/// A Thread's fields after the object header.
#[repr(C)]
// Other threads and the collector read a thread's fields while it runs, so
// each field is an atomic, a GcCell (lent under the GC lock), or fixed at
// creation. A shared `&ThreadData` is therefore always sound.
pub(crate) struct ThreadData {
    args: crate::gc::GcCell<crate::array_storage::ArrayStorage>,
    block: AtomicPtr<c_void>,
    terminal_exception: AtomicU64,
    native_thread_handle: AtomicUsize,
    registered: AtomicBool,
    value: AtomicU64,
    has_value: AtomicBool,
    main_fiber: AtomicPtr<c_void>,
    current_fiber: AtomicPtr<c_void>,
    status: AtomicU32,
    group: AtomicPtr<c_void>,
    attributes: crate::gc::GcCell<ThreadAttributes>,
    start_of_stack: AtomicPtr<c_void>,
    end_of_stack: AtomicPtr<c_void>,
    // Native handles, locks, and saved registers (src/thread_platform.c).
    platform: *mut c_void,
    suspend_status: AtomicU32,
    sleeping: AtomicBool,
    local_busy: AtomicBool,
    // Written only by this thread inside a mutex edit. Traced with all mutators stopped.
    mutexes: core::cell::UnsafeCell<crate::array_storage::ArrayStorage>,
    fiber_scheduler: AtomicU64,
    interrupts: ThreadInterrupts,
    io_read: AtomicI32,
    io_write: AtomicI32,
    last_process_status: AtomicU64,
    dispatch_cache: AtomicPtr<crate::method::DispatchCache>,
    pub(crate) allocations: crate::gc::LocalAllocations,
    // The fixed native bound. end_of_stack moves when the GC saves registers.
    machine_stack_bottom: AtomicPtr<c_void>,
}

#[repr(C)]
struct ThreadObject {
    base: crate::object::RObject,
    data: ThreadData,
}

unsafe impl crate::object::ObjectType for ThreadObject {
    const TYPE: c_int = crate::object::THREAD;
}

const _: () = assert!(core::mem::offset_of!(ThreadObject, data) == 48);
const STATUS_CREATED: u32 = 0;
const STATUS_ACTIVE: u32 = 1;
const STATUS_ABORTING: u32 = 2;
const _: () = assert!(
    core::mem::offset_of!(ThreadData, group) == 96
        && core::mem::offset_of!(ThreadData, sleeping) == 180
        && core::mem::offset_of!(ThreadData, fiber_scheduler) == 208
);

/// A Thread.
#[derive(Clone, Copy)]
pub(crate) struct ThreadRef(crate::object::Gc<ThreadObject>);

impl core::ops::Deref for ThreadRef {
    type Target = ThreadData;

    fn deref(&self) -> &ThreadData {
        unsafe { &(*self.0.as_ptr()).data }
    }
}

impl ThreadData {
    // The worker has finished all Ruby execution under the GC lock, or
    // the collector is destroying an unreachable thread. A retained
    // Thread still needs its result and exception, but never its cache.
    fn release_dispatch_cache(&self) {
        let cache = self.dispatch_cache.swap(core::ptr::null_mut(), Relaxed);
        if !cache.is_null() {
            unsafe { drop(Box::from_raw(cache)) };
        }
    }
}

impl ThreadRef {
    pub(crate) fn has_live_stack(&self) -> bool {
        read_atomic(&self.status) != STATUS_DEAD
    }

    pub(crate) fn current_fiber(&self) -> *mut c_void {
        self.current_fiber.load(core::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn set_current_fiber(&self, fiber: *mut c_void) {
        self.current_fiber.store(fiber, core::sync::atomic::Ordering::Release);
    }

    pub(crate) fn main_fiber(&self) -> *mut c_void {
        self.main_fiber.load(Relaxed)
    }

    pub(crate) fn group(&self) -> *mut c_void {
        self.group.load(Relaxed)
    }

    pub(crate) fn set_group(&self, group: *mut c_void) {
        self.group.store(group, Relaxed);
    }

    pub(crate) fn start_of_stack(&self) -> *mut c_void {
        self.start_of_stack.load(Relaxed)
    }

    pub(crate) fn set_start_of_stack(&self, start: *mut c_void) {
        self.start_of_stack.store(start, Relaxed);
    }

    pub(crate) fn fiber_scheduler(&self) -> Value {
        Value::from_bits(self.fiber_scheduler.load(Relaxed))
    }

    pub(crate) fn set_fiber_scheduler(&self, scheduler: Value) {
        self.fiber_scheduler.store(scheduler.to_bits(), Relaxed);
    }

    fn block(&self) -> Option<crate::block::BlockRef> {
        let block = self.block.load(Relaxed);
        // Only `initialize` stores here, from a live BlockRef.
        (!block.is_null()).then(|| unsafe { crate::block::BlockRef::new_unchecked(block) })
    }
}

/// The Thread `thread`; aborts for anything else.
pub(crate) fn thread_data(thread: Value) -> ThreadRef {
    let Some(thread) = crate::object::Gc::<ThreadObject>::from_value(thread) else { crate::abort() };
    ThreadRef(thread)
}

fn nat_rust_thread_set_aborting(thread: Value) {
    thread_data(thread).status.store(STATUS_ABORTING, core::sync::atomic::Ordering::SeqCst);
}

fn nat_rust_thread_set_terminal_exception(thread: Value, exception: Value) {
    let bits = if exception.is_nil() { 0 } else { exception.to_bits() };
    thread_data(thread).terminal_exception.store(bits, core::sync::atomic::Ordering::SeqCst);
}

// RUN, SLEEP, ABORTING, DEAD, or DEAD_BY_EXCEPTION for Thread#status.
fn nat_rust_thread_status(thread: Value) -> u8 {
    let data = thread_data(thread);
    match data.status.load(core::sync::atomic::Ordering::SeqCst) {
        STATUS_CREATED => 0,
        STATUS_ACTIVE => u8::from(data.sleeping.load(Relaxed)),
        STATUS_ABORTING => {
            if data.sleeping.load(Relaxed) {
                1
            } else {
                2
            }
        }
        _ => {
            if data.terminal_exception.load(core::sync::atomic::Ordering::SeqCst) != 0 {
                4
            } else {
                3
            }
        }
    }
}

/// Marks the current thread as sleeping (or not) for Thread#status.
pub(crate) fn nat_rust_thread_set_sleeping(sleeping: bool) {
    thread_data(current_thread_value()).sleeping.store(sleeping, Relaxed);
}

/// The live threads.
pub(crate) static THREAD_LIST: crate::gc::GcCell<crate::array_storage::ArrayStorage> =
    crate::gc::GcCell::new(crate::array_storage::ArrayStorage::empty());

// A copy of the thread list, for walks that allocate.
fn thread_list_snapshot() -> alloc::vec::Vec<Value> {
    THREAD_LIST.with_ref(|list| (0..list.len()).filter_map(|index| list.get(index)).collect())
}

/// The current thread's running fiber, or null before threads are set up.
pub(crate) fn current_fiber() -> *mut c_void {
    let thread = current_thread_value();
    if thread.to_bits() == 0 {
        return core::ptr::null_mut();
    }
    thread_data(thread).current_fiber()
}

pub(crate) fn machine_stack_bottom() -> *mut c_void {
    let thread = current_thread_value();
    if thread.to_bits() == 0 {
        return core::ptr::null_mut();
    }
    thread_data(thread).machine_stack_bottom.load(Relaxed)
}

pub(crate) fn last_process_status() -> Value {
    let thread = current_thread_value();
    if thread.to_bits() == 0 {
        return Value::NIL;
    }
    Value::from_bits(thread_data(thread).last_process_status.load(Relaxed))
}

pub(crate) fn set_last_process_status(status: Value) {
    thread_data(current_thread_value()).last_process_status.store(status.to_bits(), Relaxed);
}

// Only the waiting thread reads this pipe. Sharing a read end lets a
// different selector drain a raise or kill before its target wakes.
// The GC lock serializes creation, writes and close with fork and exit.
pub(crate) fn io_wake_pipe(env: crate::env::EnvRef) -> RubyResult<c_int> {
    let data = thread_data(current_thread_value());
    let fd = data.io_read.load(Relaxed);
    if fd >= 0 {
        return Ok(fd);
    }
    let _lock = crate::gc::GcLock::new();
    let mut descriptors = [-1; 2];
    let error = unsafe { nat_thread_wake_pipe(descriptors.as_mut_ptr()) };
    if error != 0 {
        return crate::errors::raise_errno_code(env, error);
    }
    let [read_end, write_end] = descriptors;
    data.io_write.store(write_end, Relaxed);
    data.io_read.store(read_end, Relaxed);
    Ok(read_end)
}

fn close_wake_pipe(data: &ThreadData, _lock: &crate::gc::GcLock) {
    for end in [&data.io_read, &data.io_write] {
        let fd = end.swap(-1, Relaxed);
        if fd >= 0 {
            crate::sys::close(fd);
        }
    }
}

fn wake_io(thread: Value) {
    let _lock = crate::gc::GcLock::new();
    let fd = thread_data(thread).io_write.load(Relaxed);
    if fd >= 0 {
        crate::sys::write_bytes(fd, b"!");
    }
}

// Closing an IO can affect several readers, unlike a thread interrupt.
pub(crate) fn nat_rust_thread_wake_all() {
    each_other_thread(wake_io);
}

fn nat_rust_fiber_current() -> Value {
    Value::from_bits(current_fiber() as u64)
}

// The value the thread's block returned, or nil while it runs.
fn nat_rust_thread_value(thread: Value) -> Value {
    let data = thread_data(thread);
    if data.has_value.load(Relaxed) {
        Value::from_bits(data.value.load(Relaxed))
    } else {
        Value::NIL
    }
}

pub(crate) fn current_fiber_value() -> Value {
    Value::from_bits(current_fiber() as u64)
}

// The thread's fiber-local storage Hash, creating it when `create` is set.
fn storage(thread: Value, create: bool) -> RubyResult<Value> {
    // The running fiber stays rooted until this thread switches fibers.
    // Another thread may switch or exit while we are reading its slot.
    let _lock = (thread.to_bits() != current_thread_value().to_bits()).then(|| {
        nat_rust_thread_wait_until_running(thread);
        crate::gc::GcLock::new()
    });
    let fiber = thread_data(thread).current_fiber();
    if fiber.is_null() {
        return Ok(Value::NIL);
    }
    crate::fiber_object::thread_storage(fiber, create).map(value)
}

static MAIN_THREAD: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Records the main thread. C++ calls this once at startup.
pub(crate) fn nat_rust_thread_set_main(thread: *mut c_void) {
    MAIN_THREAD.store(thread as u64, core::sync::atomic::Ordering::SeqCst);
}

/// The main thread, or null before startup creates it.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_main_pointer() -> *mut c_void {
    MAIN_THREAD.load(core::sync::atomic::Ordering::SeqCst) as *mut c_void
}

fn nat_rust_thread_main() -> Value {
    Value::from_bits(nat_rust_thread_main_pointer() as u64)
}

fn nat_rust_thread_is_main(thread: Value) -> bool {
    thread.to_bits() == nat_rust_thread_main_pointer() as u64
}

fn nat_rust_exception_set_cause(exception: Value, cause: Value) {
    crate::exception_object::set_cause(exception, cause);
}

extern "C" {
    fn nat_thread_create(entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void, argument: *mut c_void) -> c_int;
}

const STATUS_DEAD: u32 = 3;

fn add_to_list(thread: Value) {
    THREAD_LIST.with(|list| list.push(thread));
}

fn remove_from_list(thread: Value) {
    let mut removed = false;
    THREAD_LIST.with(|list| {
        list.retain(|existing| {
            if !removed && existing.to_bits() == thread.to_bits() {
                removed = true;
                return false;
            }
            true
        })
    });
}

// Reports an exception that ended the thread and parks it for Thread#join
// and Thread#value. With abort_on_exception, the main thread re-raises it.
fn finish_with_exception(env: crate::env::EnvRef, thread: Value, exception: u64) {
    let exception = Value::from_bits(exception);
    let killed = nat_rust_thread_is_kill_exception(exception);
    // A raise pending at the time of a kill still gets reported and raised
    // by Thread#join, but it can no longer abort the program.
    let terminal = if killed { crate::exception_object::exception_cause(exception) } else { exception };
    with_queued(thread, |_| nat_rust_thread_set_terminal_exception(thread, terminal));
    if terminal.is_nil() {
        return;
    }
    let _ = crate::top_level::handle_top_level_exception(env, terminal, false);
    if !killed && (attributes(thread).abort_on_exception || nat_rust_thread_global_abort_on_exception()) {
        let _ = crate::send_with_arguments(env, nat_rust_thread_main(), c"raise", &[terminal]);
    }
}

/// The body of a new native thread: runs the Thread's block, records how it
/// ended, and leaves the thread registry.
///
/// # Safety
///
/// Only `pthread_create` calls this, once, on the new native thread, with
/// `argument` holding the bits of a live Thread.
unsafe extern "C" fn thread_entry(argument: *mut c_void) -> *mut c_void {
    let thread = Value::from_bits(argument as u64);
    // A worker can start before pthread_create returns. Until the parent
    // publishes it, don't allocate, run Ruby, or rely on a scanned stack.
    while !thread_data(thread).registered.load(core::sync::atomic::Ordering::Acquire) {
        crate::sys::sched_yield();
    }
    unsafe { attach_native(thread) };
    // The creator can set priority before the worker publishes its handle.
    update_attributes(thread, |attributes| apply_priority(thread, attributes));
    let mut env = crate::env::StackEnv::detached();
    let env = env.as_env();

    // Active means the thread can handle anything its block throws.
    let data = thread_data(thread);
    data.status.store(STATUS_ACTIVE, core::sync::atomic::Ordering::SeqCst);

    let outcome = (|| {
        let frame = data.args.with_ref(crate::fiber_object::push_storage)?;
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut payload = 0;
        let status = { crate::block::nat_rust_run_block_checked(data.block(), env, &args, None, Value::NIL, false, &mut payload) };
        crate::read_value_outcome(status, payload)
    })();
    match outcome {
        Ok(value) => {
            // A kill that arrived after the last checkpoint isn't delivered,
            // so the joiner doesn't see it.
            let terminal = thread_terminal_exception(thread);
            if !terminal.is_nil() && nat_rust_thread_is_kill_exception(terminal) {
                nat_rust_thread_set_terminal_exception(thread, Value::NIL);
            }
            data.value.store(value.to_bits(), Relaxed);
            data.has_value.store(true, Relaxed);
        }
        Err(exit) => {
            let exception = crate::fiber_object::root_exit_exception(env, exit);
            finish_with_exception(env, thread, exception);
        }
    }

    // Only this thread changes its held list. Release removes each entry.
    while let Some(mutex) = unsafe { (*data.mutexes.get()).as_slice().last().copied() } {
        release(mutex);
    }
    let _lock = crate::gc::GcLock::new();
    close_wake_pipe(&data, &_lock);
    data.release_dispatch_cache();
    // The shutdown waiter must not see an empty registry while this thread
    // still touches runtime mutexes.
    data.status.store(STATUS_DEAD, core::sync::atomic::Ordering::SeqCst);
    unsafe { nat_thread_platform_wake_joiners(data.platform) };
    remove_from_list(thread);
    core::ptr::null_mut()
}

fn thread_error<T>(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<T> {
    crate::errors::raise(env, c"ThreadError", &[crate::errors::Part::Text(message)])
}

fn initialize(env: crate::env::EnvRef, thread: Value, args: crate::rust_method::MethodArgs, block: crate::Block<'_>) -> RubyResult<Value> {
    let data = thread_data(thread);
    if nat_rust_thread_is_main(thread) || data.block().is_some() {
        return thread_error(env, b"already initialized");
    }
    if block.is_null() {
        return thread_error(env, b"must be called with a block");
    }
    crate::thread_group_object::nat_rust_thread_group_add_default(env, thread)?;
    data.args.with(|stored| args.append_to(stored));
    data.block.store(crate::gc::cell_ptr(block.cell()), Relaxed);
    // The dynamic caller link belongs to the parent thread's stack.
    if let Some(block) = block.cell() {
        crate::block::set_block_calling_env(block, None);
    }
    let (file, line) = crate::env::env_location(env);
    let parent = attributes(current_thread_value());
    let report_on_exception = nat_rust_thread_default_report_on_exception();
    update_attributes(thread, |attributes| {
        attributes.priority = parent.priority;
        attributes.applied_priority = parent.applied_priority;
        attributes.file = file;
        attributes.line = line;
        attributes.report_on_exception = report_on_exception;
    });

    // The creator roots the Thread while pthread_create runs. Register only
    // after success so the collector never waits for a nonexistent worker.
    let error = unsafe { nat_thread_create(thread_entry, thread.to_bits() as *mut c_void) };
    if error != 0 {
        return crate::errors::raise_errno_code(env, error);
    }
    let _lock = crate::gc::GcLock::new();
    add_to_list(thread);
    data.registered.store(true, core::sync::atomic::Ordering::Release);
    Ok(thread)
}

rust_method!(nat_rust_thread_initialize, |env, thread, args, _, block| initialize(env, thread, args, block));
rust_method!(nat_rust_thread_start, |env, klass, args, _, block| { initialize(env, construct_thread(klass)?, args, block) });

pub(crate) fn current_thread_value() -> Value {
    unsafe { nat_rust_thread_current() }
}

pub(crate) fn with_constant_cache<R>(read: impl FnOnce(&crate::constant::ConstantCache) -> R) -> Option<R> {
    with_dispatch_cache(|cache| read(&cache.constants))
}

pub(crate) fn with_dispatch_cache<R>(read: impl FnOnce(&crate::method::DispatchCache) -> R) -> Option<R> {
    let thread = current_thread_value();
    if thread.to_bits() == 0 {
        return None;
    }
    let cache = thread_data(thread).dispatch_cache.load(Relaxed);
    unsafe { cache.as_ref() }.map(read)
}

/// Resolves an ordinary send. Cache entries and their roots belong to the
/// current Ruby thread, so cache hits can read them outside the GC lock.
pub(crate) fn find_dispatch_method(scope: *mut c_void, name: crate::symbol_object::SymbolRef) -> Option<crate::method::TableMethod> {
    let thread = current_thread_value();
    let thread = (thread.to_bits() != 0).then(|| thread_data(thread));
    let cache = thread.as_ref().map_or(core::ptr::null_mut(), |thread| thread.dispatch_cache.load(Relaxed));
    let global = crate::global_env::global_env();
    if let Some(cache) = unsafe { cache.as_ref() } {
        if let Some(found) = cache.get(scope, name, global.method_cache_version()) {
            return Some(found);
        }
    }

    let lock = crate::gc::GcLock::new();
    let scope = crate::module_object::ModuleRef::from_value(Value::from_bits(scope as u64))?;
    let version = global.method_cache_version();
    // A missing method and an explicit undef are equivalent for sends
    // and respond_to?. A definition invalidates both via the version.
    let found = crate::module_object::lookup_method(&lock, scope, name, None, &mut false)
        .unwrap_or(crate::method::TableMethod { method: None, visibility: 0 });
    if let Some(thread) = thread {
        let cache = if cache.is_null() {
            let cache = Box::into_raw(crate::method::DispatchCache::new());
            thread.dispatch_cache.store(cache, Relaxed);
            cache
        } else {
            cache
        };
        unsafe { &*cache }.store(&lock, scope, name, version, found);
    }
    Some(found)
}

pub(crate) fn is_main_thread(thread: Value) -> bool {
    nat_rust_thread_is_main(thread)
}

/// Whether the thread prints an exception that ends it.
pub(crate) fn reports_exceptions(thread: Value) -> bool {
    attributes(thread).report_on_exception
}

extern "C" {
    fn nat_thread_wake_pipe(descriptors: *mut c_int) -> c_int;
    fn nat_thread_platform_create() -> *mut c_void;
    fn nat_thread_platform_destroy(platform: *mut c_void);
    fn nat_thread_platform_after_fork(current: *mut c_void);
    fn nat_thread_platform_join_mutex(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_join_cond(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_wake_joiners(platform: *mut c_void);
    fn nat_thread_platform_interrupt_mutex(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_sleep_mutex(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_sleep_cond(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_attach(platform: *mut c_void, current_exception: *mut *mut c_void);
    fn nat_thread_platform_saved_state(platform: *mut c_void, start: *mut *mut c_void, end: *mut *mut c_void, exception: *mut *mut c_void);
    fn nat_thread_platform_suspend(platform: *mut c_void, handle: usize, suspend_status: *mut u32, thread: Value);
    fn nat_thread_platform_resume(platform: *mut c_void, handle: usize, suspend_status: *mut u32);
    fn nat_thread_current_stack(start: *mut *mut c_void, end: *mut *mut c_void);
    fn nat_install_signal_handlers(wake_fd: c_int);
    fn nat_set_signal_wake_fd(wake_fd: c_int);
    fn nat_rust_set_thread_current(thread: Value);
    fn nat_rust_thread_current_exception_slot() -> *mut *mut c_void;
    fn nat_gc_scan_memory(visitor: *mut c_void, start: *const c_void, end: *const c_void, fake_stack: *mut c_void);
    fn free(pointer: *mut c_void);
}

const THREAD_SIZE: usize = core::mem::size_of::<ThreadObject>();
const SUSPEND_LAUNCHING: u32 = 0;
const SUSPEND_RUNNING: u32 = 1;
const SUSPEND_SUSPENDED: u32 = 2;

fn read_atomic(value: &core::sync::atomic::AtomicU32) -> u32 {
    value.load(core::sync::atomic::Ordering::SeqCst)
}

fn write_atomic(value: &core::sync::atomic::AtomicU32, new: u32) {
    value.store(new, core::sync::atomic::Ordering::SeqCst);
}

/// A new, unstarted Thread of class `klass`.
pub(crate) fn create_thread(klass: *mut c_void) -> RubyResult<Value> {
    let platform = unsafe { nat_thread_platform_create() };
    if platform.is_null() {
        return crate::errors::raise_no_memory();
    }
    let cell = match crate::object::allocate_object(klass, crate::object::THREAD, THREAD_SIZE) {
        Ok(cell) => cell,
        Err(exit) => {
            unsafe { nat_thread_platform_destroy(platform) };
            return Err(exit);
        }
    };
    let empty = || ValueList { data: core::ptr::null_mut(), length: 0, capacity: 0 };
    unsafe {
        let Some(object) = crate::object::Gc::<ThreadObject>::from_value(Value::from_bits(cell as u64)) else { crate::abort() };
        core::ptr::addr_of_mut!((*object.as_ptr()).data).write(ThreadData {
            args: crate::gc::GcCell::new(crate::array_storage::ArrayStorage::empty()),
            block: AtomicPtr::new(core::ptr::null_mut()),
            terminal_exception: AtomicU64::new(0),
            native_thread_handle: AtomicUsize::new(0),
            registered: AtomicBool::new(false),
            value: AtomicU64::new(Value::NIL.to_bits()),
            has_value: AtomicBool::new(false),
            main_fiber: AtomicPtr::new(core::ptr::null_mut()),
            current_fiber: AtomicPtr::new(core::ptr::null_mut()),
            status: AtomicU32::new(STATUS_CREATED),
            group: AtomicPtr::new(core::ptr::null_mut()),
            attributes: crate::gc::GcCell::new(ThreadAttributes {
                name: core::ptr::null_mut(),
                variables: core::ptr::null_mut(),
                file: core::ptr::null(),
                line: 0,
                priority: 0,
                applied_priority: 0,
                abort_on_exception: false,
                report_on_exception: true,
            }),
            start_of_stack: AtomicPtr::new(core::ptr::null_mut()),
            end_of_stack: AtomicPtr::new(core::ptr::null_mut()),
            machine_stack_bottom: AtomicPtr::new(core::ptr::null_mut()),
            platform,
            suspend_status: AtomicU32::new(SUSPEND_LAUNCHING),
            sleeping: AtomicBool::new(false),
            local_busy: AtomicBool::new(false),
            mutexes: core::cell::UnsafeCell::new(crate::array_storage::ArrayStorage::empty()),
            fiber_scheduler: AtomicU64::new(Value::NIL.to_bits()),
            io_read: AtomicI32::new(-1),
            io_write: AtomicI32::new(-1),
            interrupts: ThreadInterrupts {
                pending: AtomicBool::new(false),
                queued: core::cell::UnsafeCell::new(QueuedInterrupts { pending: empty(), masks: empty(), delivering: Value::from_bits(0) }),
                lock: nat_thread_platform_interrupt_mutex(platform),
                sleep_lock: nat_thread_platform_sleep_mutex(platform),
                sleep_cond: nat_thread_platform_sleep_cond(platform),
                wakeup: core::sync::atomic::AtomicBool::new(false),
                native_unblock: core::cell::UnsafeCell::new(None),
                native_interrupt_generation: AtomicU64::new(0),
                mutex_wake: AtomicBool::new(false),
            },
            last_process_status: AtomicU64::new(Value::NIL.to_bits()),
            dispatch_cache: AtomicPtr::new(core::ptr::null_mut()),
            allocations: crate::gc::LocalAllocations::new(),
        });
    }
    Ok(Value::from_bits(cell as u64))
}

/// Thread.allocate.
pub(crate) fn construct_thread(klass: Value) -> RubyResult<Value> {
    create_thread(klass.to_bits() as *mut c_void)
}

/// # Safety
///
/// `thread` is a live Thread.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_platform(thread: Value) -> *mut c_void {
    thread_data(thread).platform
}

/// # Safety
///
/// `thread` is a live Thread.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_suspend_status(thread: Value) -> *mut u32 {
    thread_data(thread).suspend_status.as_ptr()
}

/// # Safety
///
/// `thread` is a live Thread, and `end` is that thread's current stack pointer.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_set_end_of_stack(thread: Value, end: *mut c_void) {
    thread_data(thread).end_of_stack.store(end, Relaxed);
}

/// Marks what a Thread references, and for another live thread, its stack
/// and saved registers.
///
/// # Safety
///
/// `thread` is a live Thread and `visitor` comes from the collector.
pub(crate) unsafe fn trace_thread(thread: Value, visitor: *mut c_void) {
    let data = thread_data(thread);
    let mark = |value: Value| unsafe { crate::nat_rust_visit_value(visitor, value) };
    let mark_cell = |cell: *mut c_void| unsafe { crate::nat_rust_visit_cell(visitor, cell) };
    let mark_storage = |storage: &crate::array_storage::ArrayStorage| {
        let mut index = 0;
        while let Some(value) = storage.get(index) {
            mark(value);
            index = index.wrapping_add(1);
        }
    };
    let mark_list = |list: &ValueList| {
        let mut index = 0;
        while let Some(value) = list.get(index) {
            mark(value);
            index = index.wrapping_add(1);
        }
    };
    // Every other thread is suspended, so the queue isn't changing.
    let queued = unsafe { &*data.interrupts.queued.get() };
    data.args.with_ref(|args| mark_storage(args));
    mark_cell(crate::gc::cell_ptr(data.block()));
    mark(Value::from_bits(data.terminal_exception.load(core::sync::atomic::Ordering::SeqCst)));
    mark(queued.delivering);
    if data.has_value.load(Relaxed) {
        mark(Value::from_bits(data.value.load(Relaxed)));
    }
    let attributes = data.attributes.with_ref(|attributes| *attributes);
    mark_cell(attributes.name);
    mark_cell(attributes.variables);
    mark_storage(unsafe { &*data.mutexes.get() });
    mark(data.fiber_scheduler());
    mark(Value::from_bits(data.last_process_status.load(Relaxed)));
    mark_cell(KILL_CLASS.load(core::sync::atomic::Ordering::Acquire));
    mark_cell(data.group());
    mark_list(&queued.masks);
    mark_list(&queued.pending);
    mark_cell(data.current_fiber());
    mark_cell(data.main_fiber());
    // A dead thread's stack may already be gone; nothing it held matters.
    if read_atomic(&data.status) == STATUS_DEAD {
        return;
    }
    if let Some(cache) = unsafe { data.dispatch_cache.load(Relaxed).as_ref() } {
        unsafe { cache.trace(visitor) };
    }
    // The collecting thread scans its own stack as a root, and a launching
    // thread has nothing on its stack yet.
    if thread.to_bits() == current_thread_value().to_bits() || read_atomic(&data.suspend_status) == SUSPEND_LAUNCHING {
        return;
    }
    let fake_stack = crate::fiber_object::nat_rust_fiber_fake_stack(data.current_fiber());
    unsafe { nat_gc_scan_memory(visitor, data.end_of_stack.load(Relaxed), data.start_of_stack(), fake_stack) };
    let (mut start, mut end, mut exception) = (core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut());
    unsafe { nat_thread_platform_saved_state(data.platform, &mut start, &mut end, &mut exception) };
    // Unwinding can keep the exception outside the thread's stack.
    mark_cell(exception);
    unsafe { nat_gc_scan_memory(visitor, start, end, core::ptr::null_mut()) };
}

/// Thread cleanup publishes STATUS_DEAD under the GC lock. Native
/// resources are reclaimed by pthreads independently of Ruby Thread#join.
pub(crate) fn thread_collectible(thread: Value) -> bool {
    read_atomic(&thread_data(thread).status) == STATUS_DEAD
}

/// Releases a collected Thread's native resources.
///
/// # Safety
///
/// `thread` is a Thread being collected.
pub(crate) unsafe fn drop_thread(thread: Value) {
    let data = thread_data(thread);
    let queued = unsafe { &*data.interrupts.queued.get() };
    unsafe {
        free(queued.pending.data.cast());
        free(queued.masks.data.cast());
        data.release_dispatch_cache();
        data.args.with(|args| args.free_buffer());
        (*data.mutexes.get()).free_buffer();
        nat_thread_platform_destroy(data.platform);
    }
}

// Waits until a new thread can handle anything sent to it.
fn nat_rust_thread_wait_until_running(thread: Value) {
    let data = thread_data(thread);
    while read_atomic(&data.status) == STATUS_CREATED {
        crate::sys::sched_yield();
    }
}

// The thread's main fiber runs on its own stack; create it on first use.
fn build_main_fiber(thread: Value) {
    let data = thread_data(thread);
    let pointer = thread.to_bits() as *mut c_void;
    if data.main_fiber().is_null() {
        let fiber = unsafe { crate::fiber_object::nat_rust_create_main_fiber(pointer, data.start_of_stack()) };
        data.main_fiber.store(fiber, Relaxed);
        data.set_current_fiber(fiber);
    } else {
        unsafe { crate::fiber_object::nat_rust_attach_main_fiber(data.main_fiber(), pointer, data.start_of_stack()) };
    }
}

fn set_stack_bounds(thread: Value) {
    let data = thread_data(thread);
    let (mut start, mut end) = (core::ptr::null_mut(), core::ptr::null_mut());
    unsafe { nat_thread_current_stack(&mut start, &mut end) };
    data.set_start_of_stack(start);
    data.end_of_stack.store(end, Relaxed);
    data.machine_stack_bottom.store(end, Relaxed);
}

/// Binds the calling native thread to `thread`: the thread-locals, the native
/// handles the collector suspends it with, its stack bounds, and its main
/// fiber. Runs first on a new thread.
///
/// # Safety
///
/// Runs once, first, on the native thread created for `thread`.
unsafe fn attach_native(thread: Value) {
    unsafe { nat_rust_set_thread_current(thread) };
    let data = thread_data(thread);
    unsafe { nat_thread_platform_attach(data.platform, nat_rust_thread_current_exception_slot()) };
    data.native_thread_handle.store(unsafe { pthread_self() }, Relaxed);
    set_stack_bounds(thread);
    // Publish GC readiness only after both stack bounds are set.
    write_atomic(&data.suspend_status, SUSPEND_RUNNING);
    build_main_fiber(thread);
}

static PROCESS_ID: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);

/// Creates the main thread and its fiber during startup.
/// # Safety
///
/// Runs once during startup, on the main thread, before other threads exist.
pub(crate) unsafe fn nat_rust_prepare_main_thread() {
    PROCESS_ID.store(crate::sys::getpid(), core::sync::atomic::Ordering::Release);
    let object = crate::global_env::global_env().class(crate::object::BuiltinClass::Object);
    let Some(klass) = crate::constant::own_constant_value(Value::from_bits(object as u64), b"Thread") else { crate::abort() };
    let Ok(thread) = create_thread(klass.to_bits() as *mut c_void) else {
        crate::errors::write_stderr(b"[FATAL] could not create the main thread\n");
        crate::abort();
    };
    let data = thread_data(thread);
    write_atomic(&data.status, STATUS_ACTIVE);
    nat_rust_thread_set_main(thread.to_bits() as *mut c_void);
    unsafe { attach_native(thread) };
}

/// Finishes the main thread once the runtime is up: its thread group, stack
/// bounds, registry entry, the wake pipe, and the signal handlers.
pub(crate) fn start_main_thread(env: crate::env::EnvRef) -> RubyResult<()> {
    let thread = nat_rust_thread_main();
    crate::thread_group_object::nat_rust_thread_group_add_default(env, thread)?;
    set_stack_bounds(thread);
    build_main_fiber(thread);
    add_to_list(thread);
    io_wake_pipe(env)?;
    unsafe { nat_install_signal_handlers(thread_data(thread).io_write.load(Relaxed)) };
    Ok(())
}

/// Only the forking thread exists in a child process. The others are dead
/// there, and the collector must not wait for them to stop.
pub(crate) fn nat_rust_thread_reset_after_fork(env: crate::env::EnvRef) -> RubyResult<()> {
    let lock = crate::gc::GcLock::new();
    unsafe { nat_set_signal_wake_fd(-1) };
    let current = current_thread_value();
    unsafe { nat_thread_platform_after_fork(thread_data(current).platform) };
    THREAD_LIST.with(|registry| {
        let mut index = 0;
        while let Some(thread) = registry.get(index) {
            let data = thread_data(thread);
            close_wake_pipe(&data, &lock);
            // Fork reserved local access before copying the heap. No other
            // thread survives in the child, including any mutex waiters.
            let held = unsafe { &mut *data.mutexes.get() };
            for &value in held.as_slice() {
                let mutex = mutex_object(value);
                unsafe { (*(*mutex.as_ptr()).waiters.get()).clear() };
                if thread.to_bits() != current.to_bits() {
                    mutex.set_owner(Value::from_bits(0), Value::from_bits(0));
                }
            }
            if thread.to_bits() != current.to_bits() {
                held.truncate(0);
                write_atomic(&data.status, STATUS_DEAD);
            }
            index = index.wrapping_add(1);
        }
        registry.truncate(0);
        registry.push(current);
    });
    nat_rust_thread_set_main(current.to_bits() as *mut c_void);
    io_wake_pipe(env)?;
    unsafe { nat_set_signal_wake_fd(thread_data(current).io_write.load(Relaxed)) };
    Ok(())
}

// `callback` must not touch the thread list.
fn each_other_thread(mut callback: impl FnMut(Value)) {
    let current = current_thread_value().to_bits();
    THREAD_LIST.with_ref(|registry| {
        let mut index = 0;
        while let Some(thread) = registry.get(index) {
            if thread.to_bits() != current {
                callback(thread);
            }
            index = index.wrapping_add(1);
        }
    });
}

fn all_threads(test: impl Fn(&ThreadData) -> bool, skip_current: bool) -> bool {
    let current = current_thread_value().to_bits();
    THREAD_LIST.with_ref(|registry| {
        let mut index = 0;
        while let Some(thread) = registry.get(index) {
            if !(skip_current && thread.to_bits() == current) && !test(&thread_data(thread)) {
                return false;
            }
            index = index.wrapping_add(1);
        }
        true
    })
}

// The collector reserves the same flag before suspending any thread.
// Never run Ruby, switch fibers, allocate GC cells or acquire the GC lock
// while holding this guard. On contention drop back to the heap lock.
pub(crate) struct LocalGuard(ThreadRef);

impl Drop for LocalGuard {
    fn drop(&mut self) {
        self.0.local_busy.store(false, core::sync::atomic::Ordering::Release);
    }
}

pub(crate) fn try_local(thread: ThreadRef) -> Option<LocalGuard> {
    if thread.local_busy.swap(true, core::sync::atomic::Ordering::Acquire) {
        return None;
    }
    Some(LocalGuard(thread))
}

pub(crate) fn edit_arguments<R>(current: Value, edit: impl FnOnce() -> R) -> R {
    if current.to_bits() != 0 {
        if let Some(_guard) = try_local(thread_data(current)) {
            return edit();
        }
    }
    // The collector reserved this thread. Wait without holding a local lock.
    let _lock = crate::gc::GcLock::new();
    edit()
}

// The caller holds the GC lock. Reserve local access before collection
// or fork so the child cannot inherit a partially edited buffer.
pub(crate) fn reserve_local_access() {
    each_other_thread(|thread| {
        let data = thread_data(thread);
        while data.local_busy.swap(true, core::sync::atomic::Ordering::Acquire) {
            crate::sys::sched_yield();
        }
    });
}

pub(crate) fn release_local_access() {
    each_other_thread(|thread| thread_data(thread).local_busy.store(false, core::sync::atomic::Ordering::Release));
}

/// Suspends every thread but the collecting one, saving their registers, so the
/// collector can scan them. The caller holds the GC lock.
pub(crate) fn stop_the_world() {
    while !all_threads(|data| read_atomic(&data.suspend_status) != SUSPEND_LAUNCHING, false) {
        crate::sys::sched_yield();
    }
    // Reserve all thread-local state before suspending anyone. No worker can be
    // stopped in a buffer resize or while another worker needs its allocator.
    thread_data(current_thread_value()).allocations.revoke();
    reserve_local_access();
    each_other_thread(|thread| thread_data(thread).allocations.revoke());
    each_other_thread(|thread| {
        let data = thread_data(thread);
        unsafe {
            nat_thread_platform_suspend(data.platform, data.native_thread_handle.load(Relaxed), data.suspend_status.as_ptr(), thread)
        };
    });
    while !all_threads(|data| read_atomic(&data.suspend_status) == SUSPEND_SUSPENDED, true) {
        crate::sys::sched_yield();
    }
}

/// Resumes the threads `stop_the_world` suspended.
pub(crate) fn wake_up_the_world() {
    each_other_thread(|thread| {
        let data = thread_data(thread);
        data.local_busy.store(false, core::sync::atomic::Ordering::Release);
        unsafe { nat_thread_platform_resume(data.platform, data.native_thread_handle.load(Relaxed), data.suspend_status.as_ptr()) };
    });
    while !all_threads(|data| read_atomic(&data.suspend_status) == SUSPEND_RUNNING, false) {
        crate::sys::sched_yield();
    }
}

static KILL_CLASS: core::sync::atomic::AtomicPtr<c_void> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

// The class of the exception Thread#kill unwinds a thread with: a hidden
// BasicObject subclass that ordinary `rescue` clauses can't catch.
fn thread_kill_class() -> RubyResult<*mut c_void> {
    let existing = KILL_CLASS.load(core::sync::atomic::Ordering::Acquire);
    if !existing.is_null() {
        return Ok(existing);
    }
    let _lock = crate::gc::GcLock::new();
    let basic_object = Value::from_bits(crate::global_env::global_env().class(crate::object::BuiltinClass::BasicObject) as u64);
    let metaclass = crate::object::value_class(basic_object);
    let class = crate::class_object::create_class(metaclass)?;
    crate::class_object::initialize_named_subclass(class, basic_object, c"ThreadKillError")?;
    KILL_CLASS.store(class.to_bits() as *mut c_void, core::sync::atomic::Ordering::Release);
    Ok(class.to_bits() as *mut c_void)
}

fn nat_rust_thread_kill_exception(_env: crate::env::EnvRef) -> Value {
    thread_kill_class().and_then(|class| crate::exception_object::allocate_exception(class, Value::NIL)).unwrap_or(Value::NIL)
}

pub(crate) fn nat_rust_thread_is_kill_exception(exception: Value) -> bool {
    let class = KILL_CLASS.load(core::sync::atomic::Ordering::Acquire);
    !class.is_null() && crate::object::value_class(exception) == class
}

// Kills every other thread and waits for them to finish, at exit.
fn terminate_all(env: crate::env::EnvRef) {
    // A forked child keeps the parent's registry, but those native threads
    // don't exist here, so waiting for them would hang.
    if crate::sys::getpid() != PROCESS_ID.load(core::sync::atomic::Ordering::Acquire) {
        return;
    }
    loop {
        let Ok((pending, _pending_array)) = Gc::<ArrayObject>::create(0) else { return };
        {
            let _lock = crate::gc::GcLock::new();
            let main = nat_rust_thread_main_pointer() as u64;
            for thread in thread_list_snapshot().into_iter().filter(|thread| thread.to_bits() != main) {
                pending.push(thread);
            }
        }
        if pending.len() == 0 {
            break;
        }
        let mut index = 0;
        while let Some(thread) = pending.get(index) {
            let status = read_atomic(&thread_data(thread).status);
            if status != STATUS_DEAD && status != STATUS_ABORTING {
                let _ = crate::send_with_arguments(env, thread, c"kill", &[]);
            }
            index = index.wrapping_add(1);
        }
        crate::sys::sched_yield();
    }
}

/// Exits the process: at exit on the main thread, stops the other threads
/// and, when asked, frees the heap.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_clean_up_and_exit(status: c_int) -> ! {
    extern "C" {
        fn exit(status: c_int) -> !;
    }
    if current_thread_value().to_bits() == nat_rust_thread_main_pointer() as u64 {
        if let Some(env) = crate::global_env::global_env().main_env() {
            terminate_all(env);
            crate::c_extension::run_vm_exit_callbacks();
        }
        if crate::gc::nat_rust_heap_release_at_exit() {
            crate::native_profiler::nat_rust_profiler_free();
        }
    }
    unsafe { exit(status) }
}
