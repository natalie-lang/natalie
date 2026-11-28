// Thread attributes, locals, interrupts (Thread#raise, #kill,
// handle_interrupt), wakeup, and sleep.

use crate::{
    integer_methods::integer_error,
    Status,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments, send_with_block, top_level_constant,
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_void};

type Ne = *mut c_void;

// Shared with the native ThreadObject, which marks the name and variables
// for the collector.
#[repr(C)]
struct ThreadAttributes {
    name: *mut c_void,
    variables: *mut c_void,
    file: *const c_char,
    line: usize,
    priority: i64,
    abort_on_exception: bool,
    report_on_exception: bool,
}

const RUN: u8 = 0;
const SLEEP: u8 = 1;
const ABORTING: u8 = 2;
const DEAD: u8 = 3;
const DEAD_BY_EXCEPTION: u8 = 4;

// Room for sched_param on macOS (8 bytes) and Linux (4 bytes).
#[repr(C)]
struct SchedParam {
    priority: c_int,
    opaque: [u8; 4],
}

const SCHED_RR: c_int = 2;

extern "C" {
    fn strlen(text: *const c_char) -> usize;
    fn pthread_self() -> usize;
    fn pthread_getschedparam(thread: usize, policy: *mut c_int, param: *mut SchedParam) -> c_int;
    fn pthread_setschedparam(thread: usize, policy: c_int, param: *const SchedParam) -> c_int;
}

fn attributes(thread: Value) -> &'static mut ThreadAttributes {
    unsafe { &mut *nat_rust_thread_attributes(thread) }
}

fn value(pointer: *mut c_void) -> Value {
    if pointer.is_null() { Value::NIL } else { Value::from_bits(pointer as u64) }
}

fn empty_array(ne: Ne) -> RubyResult<Value> {
    crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array)
}

// Thread locals are keyed by Symbol; Strings convert.
fn local_key(env: *mut c_void, key: Value, ne: Ne) -> RubyResult<Value> {
    let mut key = key;
    if unsafe { crate::object::is_string(key) } || crate::responds_to(env, key, c"to_str", ne)? {
        let string = coerce_value(env, key, ValueConversion::String, ne)?;
        key = send_with_arguments(env, string, c"to_sym", &[], ne)?;
    }
    let symbol = top_level_constant(env, c"Symbol", ne)?;
    if !send_with_arguments(env, key, c"is_a?", &[symbol], ne)?.is_truthy() {
        let message = send_with_arguments(env, key, c"inspect", &[], ne)?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" is not a symbol", ne)?], ne)?;
        let class = top_level_constant(env, c"TypeError", ne)?;
        let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    Ok(key)
}

fn assert_locals_mutable(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<()> {
    if unsafe { crate::object::nat_rust_value_is_frozen(thread) } {
        return integer_error(env, c"FrozenError", c"can't modify frozen thread locals", ne);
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

fn thread_status(thread: Value, ne: Ne) -> RubyResult<Value> {
    match unsafe { nat_rust_thread_status(thread) } {
        DEAD => Ok(Value::from_bool(false)),
        DEAD_BY_EXCEPTION => Ok(Value::NIL),
        status => crate::format_start(status_name(status), ne),
    }
}

// "#<Thread:0x... file:line status>".
fn thread_to_s(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<Value> {
    let class = send_with_arguments(env, thread, c"class", &[], ne)?;
    let output = crate::format_start(c"#<", ne)?;
    let push = |part: Value| send_with_arguments(env, output, c"<<", &[part], ne).map(|_| ());
    push(send_with_arguments(env, class, c"inspect", &[], ne)?)?;
    push(crate::format_start(c":0x", ne)?)?;
    let id = send_with_arguments(env, thread, c"object_id", &[], ne)?;
    push(send_with_arguments(env, id, c"to_s", &[Value::from_fixnum(16)], ne)?)?;
    let state = attributes(thread);
    if !state.file.is_null() && state.line != 0 {
        let file = state.file;
        let line = state.line;
        push(crate::format_start(c" ", ne)?)?;
        let length = unsafe { strlen(file) };
        let name = crate::string_object::string_from_bytes(file.cast(), length, crate::string_object::utf8_encoding(), ne)?;
        push(name)?;
        push(crate::format_start(c":", ne)?)?;
        push(send_with_arguments(env, Value::from_fixnum(line as i64), c"to_s", &[], ne)?)?;
    }
    push(crate::format_start(c" ", ne)?)?;
    push(crate::format_start(status_name(unsafe { nat_rust_thread_status(thread) }), ne)?)?;
    push(crate::format_start(c">", ne)?)?;
    let binary = top_level_constant(env, c"Encoding", ne)?;
    let binary = send_with_arguments(env, binary, c"const_get", &[crate::value::intern_method_name(c"BINARY", ne)?], ne)?;
    send_with_arguments(env, output, c"force_encoding", &[binary], ne)
}

fn set_name(env: *mut c_void, thread: Value, name: Value, ne: Ne) -> RubyResult<Value> {
    if name.is_nil() {
        attributes(thread).name = core::ptr::null_mut();
        return Ok(name);
    }
    let string = coerce_value(env, name, ValueConversion::String, ne)?;
    let bytes = unsafe { crate::string_object::string_bytes_address(string.to_bits() as *mut c_void) };
    let length = unsafe { crate::string_object::string_length_at(string.to_bits() as *mut c_void) };
    if unsafe { strlen(bytes.cast()) } != length {
        return integer_error(env, c"ArgumentError", c"string contains null byte", ne);
    }
    let copy = send_with_arguments(env, string, c"dup", &[], ne)?;
    let copy = send_with_arguments(env, copy, c"freeze", &[], ne)?;
    attributes(thread).name = copy.to_bits() as *mut c_void;
    Ok(name)
}

fn set_priority(env: *mut c_void, thread: Value, priority: Value, ne: Ne) -> RubyResult<Value> {
    let number = coerce_value(env, priority, ValueConversion::Integer, ne)?;
    let Some(number) = number.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", ne);
    };
    let clamped = if number > 3 { 3 } else if number < -3 { -3 } else { number };
    attributes(thread).priority = clamped;
    let mut param = SchedParam { priority: 0, opaque: [0; 4] };
    let mut policy = 0;
    // The scheduler may refuse; Ruby ignores that.
    unsafe {
        pthread_getschedparam(pthread_self(), &mut policy, &mut param);
        param.priority = clamped as c_int;
        pthread_setschedparam(pthread_self(), SCHED_RR, &param);
    }
    Ok(priority)
}

fn storage(thread: Value, create: bool) -> Value {
    value(unsafe { nat_rust_thread_storage(thread, create) })
}

unsafe fn thread_fetch(
    env: *mut c_void, thread: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let key = local_key(env, args.get(0), ne)?;
    let mut hash = storage(thread, false);
    if hash.is_nil() {
        let class = top_level_constant(env, c"Hash", ne)?;
        hash = send_with_arguments(env, class, c"new", &[], ne)?;
    }
    if args.len() > 1 {
        send_with_block(env, hash, c"fetch", &[key, args.get(1)], block, ne)
    } else {
        send_with_block(env, hash, c"fetch", &[key], block, ne)
    }
}

rust_method!(nat_rust_thread_name, |_, thread, _, _, _, _| Ok(value(attributes(thread).name)));
rust_method!(nat_rust_thread_set_name, |env, thread, args, _, _, ne| set_name(env, thread, args.get(0), ne));
rust_method!(nat_rust_thread_priority, |_, thread, _, _, _, _| Ok(Value::from_fixnum(attributes(thread).priority)));
rust_method!(nat_rust_thread_set_priority, |env, thread, args, _, _, ne| set_priority(env, thread, args.get(0), ne));
rust_method!(nat_rust_thread_status_method, |_, thread, _, _, _, ne| thread_status(thread, ne));
rust_method!(nat_rust_thread_alive_p, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(!matches!(unsafe { nat_rust_thread_status(thread) }, DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_stop_p, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(matches!(unsafe { nat_rust_thread_status(thread) }, SLEEP | DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_to_s, |env, thread, _, _, _, ne| thread_to_s(env, thread, ne));
rust_method!(nat_rust_thread_abort_on_exception, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(attributes(thread).abort_on_exception))
});
rust_method!(nat_rust_thread_set_abort_on_exception, |_, thread, args, _, _, _| {
    attributes(thread).abort_on_exception = args.get(0).is_truthy();
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_report_on_exception, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(attributes(thread).report_on_exception))
});
rust_method!(nat_rust_thread_set_report_on_exception, |_, thread, args, _, _, _| {
    attributes(thread).report_on_exception = args.get(0).is_truthy();
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_variable_p, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, variables, c"key?", &[key], ne)
});
rust_method!(nat_rust_thread_variable_get, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, variables, c"[]", &[key], ne)
});
rust_method!(nat_rust_thread_variable_set, |env, thread, args, _, _, ne| {
    assert_locals_mutable(env, thread, ne)?;
    let key = local_key(env, args.get(0), ne)?;
    let new_value = args.get(1);
    if attributes(thread).variables.is_null() {
        let class = top_level_constant(env, c"Hash", ne)?;
        let hash = send_with_arguments(env, class, c"new", &[], ne)?;
        attributes(thread).variables = hash.to_bits() as *mut c_void;
    }
    let variables = value(attributes(thread).variables);
    if new_value.is_nil() {
        send_with_arguments(env, variables, c"delete", &[key], ne)?;
        return Ok(new_value);
    }
    send_with_arguments(env, variables, c"[]=", &[key, new_value], ne)?;
    Ok(new_value)
});
rust_method!(nat_rust_thread_variables, |env, thread, _, _, _, ne| {
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return empty_array(ne);
    }
    send_with_arguments(env, variables, c"keys", &[], ne)
});
rust_method!(nat_rust_thread_local_get, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, false);
    if hash.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, hash, c"[]", &[key], ne)
});
rust_method!(nat_rust_thread_local_set, |env, thread, args, _, _, ne| {
    assert_locals_mutable(env, thread, ne)?;
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, true);
    send_with_arguments(env, hash, c"[]=", &[key, args.get(1)], ne)?;
    Ok(args.get(1))
});
rust_method!(nat_rust_thread_fetch, thread_fetch);
rust_method!(nat_rust_thread_key_p, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, false);
    if hash.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, hash, c"key?", &[key], ne)
});
rust_method!(nat_rust_thread_keys, |env, thread, _, _, _, ne| {
    let hash = storage(thread, false);
    if hash.is_nil() {
        return empty_array(ne);
    }
    send_with_arguments(env, hash, c"keys", &[], ne)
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
        if index < self.length { Some(unsafe { self.data.wrapping_add(index).read() }) } else { None }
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
// `sleep_lock`. A thread never holds both locks at once except that sleep
// briefly takes `lock` (to deliver interrupts) while holding `sleep_lock`;
// raise takes them one after the other.
#[repr(C)]
struct ThreadInterrupts {
    pending: ValueList,
    masks: ValueList,
    delivering: Value,
    lock: *mut c_void,
    sleep_lock: *mut c_void,
    sleep_cond: *mut c_void,
    wakeup: bool,
}

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanoseconds: core::ffi::c_long,
}

#[cfg(target_os = "macos")]
const CLOCK_MONOTONIC: c_int = 6;
#[cfg(not(target_os = "macos"))]
const CLOCK_MONOTONIC: c_int = 1;
const CLOCK_REALTIME: c_int = 0;

extern "C" {
    fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
    pub(crate) fn nat_rust_thread_current() -> Value;
    fn nat_rust_create_exception_for_raise(
        env: *mut c_void, args: *mut c_void, current: *mut c_void, ne: Ne, payload: *mut u64,
    ) -> Status;
    fn pthread_mutex_lock(mutex: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(mutex: *mut c_void) -> c_int;
    fn pthread_cond_wait(cond: *mut c_void, mutex: *mut c_void) -> c_int;
    fn pthread_cond_timedwait(cond: *mut c_void, mutex: *mut c_void, deadline: *const Timespec) -> c_int;
    fn pthread_cond_signal(cond: *mut c_void) -> c_int;
    fn clock_gettime(clock: c_int, time: *mut Timespec) -> c_int;
    fn exit(status: c_int) -> !;
}

fn interrupts(thread: Value) -> &'static mut ThreadInterrupts {
    unsafe { &mut (*thread_data(thread)).interrupts }
}

struct Locked(*mut c_void);

impl Locked {
    fn new(mutex: *mut c_void) -> Self {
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
        unsafe { nat_rust_thread_set_sleeping(true) };
        Sleeping
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        unsafe { nat_rust_thread_set_sleeping(false) };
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

fn timing_of(symbol: Value, ne: Ne) -> RubyResult<Option<Timing>> {
    let is = |name: &core::ffi::CStr| crate::value::intern_method_name(name, ne).map(|value| value.to_bits() == symbol.to_bits());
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
fn timing_for(env: *mut c_void, state: &ThreadInterrupts, exception: Value, ne: Ne) -> RubyResult<Timing> {
    if state.masks.length == 0 {
        return Ok(Timing::Immediate);
    }
    let class = send_with_arguments(env, exception, c"class", &[], ne)?;
    let ancestors = send_with_arguments(env, class, c"ancestors", &[], ne)?;
    let count = crate::array_object::ArrayHandle::from_value(ancestors).map(|handle| handle.len()).unwrap_or(0);
    let mut mask_index = state.masks.length;
    while mask_index > 0 {
        mask_index = mask_index.wrapping_sub(1);
        let Some(mask) = state.masks.get(mask_index) else { continue };
        let mut ancestor_index = 0;
        while ancestor_index < count {
            let ancestor = crate::array_object::ArrayHandle::from_value(ancestors)
                .and_then(|handle| handle.get(ancestor_index))
                .unwrap_or(Value::NIL);
            ancestor_index = ancestor_index.wrapping_add(1);
            if !send_with_arguments(env, mask, c"key?", &[ancestor], ne)?.is_truthy() {
                continue;
            }
            let symbol = send_with_arguments(env, mask, c"[]", &[ancestor], ne)?;
            return Ok(timing_of(symbol, ne)?.unwrap_or(Timing::Immediate));
        }
    }
    Ok(Timing::Immediate)
}

fn raise_value<T>(env: *mut c_void, exception: Value, ne: Ne) -> RubyResult<T> {
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }?;
    extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

// Restores the thread's delivering exception when dropped.
struct Delivering {
    thread: Value,
    previous: Value,
}

impl Drop for Delivering {
    fn drop(&mut self) {
        let state = interrupts(self.thread);
        let _locked = Locked::new(state.lock);
        state.delivering = self.previous;
    }
}

// Throws a parked ThreadKillError, or the first queued exception whose mask
// timing allows delivery at this checkpoint.
fn deliver_pending(env: *mut c_void, thread: Value, checkpoint: Checkpoint, ne: Ne) -> RubyResult<()> {
    let terminal = unsafe { crate::thread_object::thread_terminal_exception(thread) };
    if !terminal.is_nil() && unsafe { nat_rust_thread_is_kill_exception(terminal) } {
        unsafe { nat_rust_thread_set_terminal_exception(thread, Value::NIL) };
        return raise_value(env, terminal, ne);
    }
    let state = interrupts(thread);
    let mut chosen = None;
    {
        let _locked = Locked::new(state.lock);
        let mut index = 0;
        while let Some(exception) = state.pending.get(index) {
            let timing = timing_for(env, state, exception, ne)?;
            let deliverable = timing == Timing::Immediate || (checkpoint == Checkpoint::Blocking && timing == Timing::OnBlocking);
            if deliverable {
                chosen = Some((exception, state.delivering));
                state.delivering = exception;
                state.pending.remove(index);
                break;
            }
            index = index.wrapping_add(1);
        }
    }
    let Some((exception, previous)) = chosen else { return Ok(()) };
    // Normalizing can run Ruby and reach another checkpoint; the exception
    // stays visible to Thread#kill until then.
    let _delivering = Delivering { thread, previous };
    if unsafe { nat_rust_thread_is_kill_exception(exception) } {
        return raise_value(env, exception, ne);
    }
    let normalized = send_with_arguments(env, exception, c"exception", &[], ne)?;
    let exception_class = top_level_constant(env, c"Exception", ne)?;
    if !send_with_arguments(env, normalized, c"is_a?", &[exception_class], ne)?.is_truthy() {
        return integer_error(env, c"TypeError", c"exception object expected", ne);
    }
    raise_value(env, normalized, ne)
}

fn notify(thread: Value, set_wakeup: bool) {
    let state = interrupts(thread);
    let _locked = Locked::new(state.sleep_lock);
    if set_wakeup {
        state.wakeup = true;
    }
    unsafe { pthread_cond_signal(state.sleep_cond) };
}

fn is_dead(thread: Value) -> bool {
    matches!(unsafe { nat_rust_thread_status(thread) }, DEAD | DEAD_BY_EXCEPTION)
}

fn thread_raise(env: *mut c_void, thread: Value, args: MethodArgs, ne: Ne) -> RubyResult<Value> {
    if is_dead(thread) {
        return Ok(Value::NIL);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_create_exception_for_raise(env, args.frame().cast_mut(), core::ptr::null_mut(), ne, &mut detail) };
    let exception = crate::read_value_outcome(status, detail)?;
    let state = interrupts(thread);
    if thread.to_bits() == unsafe { nat_rust_thread_current() }.to_bits() {
        let immediate = {
            let _locked = Locked::new(state.lock);
            let timing = timing_for(env, state, exception, ne)?;
            if timing != Timing::Immediate {
                state.pending.push(exception);
            }
            timing == Timing::Immediate
        };
        if immediate {
            return raise_value(env, exception, ne);
        }
        return Ok(Value::NIL);
    }
    {
        let _locked = Locked::new(state.lock);
        state.pending.push(exception);
    }
    notify(thread, false);
    // Threads blocked in read or select need the wake pipe.
    nat_rust_thread_wake_all();
    Ok(Value::NIL)
}

fn thread_wakeup(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<Value> {
    if is_dead(thread) {
        return integer_error(env, c"ThreadError", c"killed thread", ne);
    }
    unsafe { nat_rust_thread_wait_until_running(thread) };
    notify(thread, true);
    Ok(thread)
}

fn thread_kill(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<Value> {
    if unsafe { nat_rust_thread_is_main(thread) } {
        unsafe { exit(0) };
    }
    if is_dead(thread) {
        return Ok(thread);
    }
    unsafe {
        nat_rust_thread_wait_until_running(thread);
        nat_rust_thread_set_aborting(thread);
    }
    let exception = unsafe { nat_rust_thread_kill_exception(env) };
    // The thread is dying, so queued raises are dropped; the latest one
    // becomes the cause for diagnostics.
    {
        let state = interrupts(thread);
        let _locked = Locked::new(state.lock);
        if let Some(last) = state.pending.last() {
            unsafe { nat_rust_exception_set_cause(exception, last) };
            state.pending.length = 0;
        } else if state.delivering.to_bits() != 0 && !state.delivering.is_nil() {
            unsafe { nat_rust_exception_set_cause(exception, state.delivering) };
        }
    }
    if thread.to_bits() == unsafe { nat_rust_thread_current() }.to_bits() {
        return raise_value(env, exception, ne);
    }
    // Parked here, the kill preempts the queue at the next checkpoint.
    unsafe { nat_rust_thread_set_terminal_exception(thread, exception) };
    thread_wakeup(env, thread, ne)?;
    nat_rust_thread_wake_all();
    Ok(thread)
}

fn pending_interrupt(env: *mut c_void, thread: Value, class: Option<Value>, ne: Ne) -> RubyResult<bool> {
    let state = interrupts(thread);
    let _locked = Locked::new(state.lock);
    if state.pending.length == 0 {
        return Ok(false);
    }
    let Some(class) = class else { return Ok(true) };
    let module = top_level_constant(env, c"Module", ne)?;
    if !send_with_arguments(env, class, c"is_a?", &[module], ne)?.is_truthy() {
        return integer_error(env, c"TypeError", c"class or module required", ne);
    }
    let mut index = 0;
    while let Some(exception) = state.pending.get(index) {
        if send_with_arguments(env, exception, c"is_a?", &[class], ne)?.is_truthy() {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

// Validates the whole mask before pushing a frozen copy, so a bad mask never
// leaves a partial frame behind.
fn push_interrupt_mask(env: *mut c_void, mask: Value, ne: Ne) -> RubyResult<Value> {
    let mask = coerce_value(env, mask, ValueConversion::Hash, ne)?;
    let values = send_with_arguments(env, mask, c"values", &[], ne)?;
    let count = crate::array_object::ArrayHandle::from_value(values).map(|handle| handle.len()).unwrap_or(0);
    let symbol = top_level_constant(env, c"Symbol", ne)?;
    let mut index = 0;
    while index < count {
        let value = crate::array_object::ArrayHandle::from_value(values).and_then(|handle| handle.get(index)).unwrap_or(Value::NIL);
        index = index.wrapping_add(1);
        let valid = send_with_arguments(env, value, c"is_a?", &[symbol], ne)?.is_truthy() && timing_of(value, ne)?.is_some();
        if !valid {
            return integer_error(env, c"ArgumentError", c"unknown mask signature", ne);
        }
    }
    let hash = top_level_constant(env, c"Hash", ne)?;
    let copy = send_with_arguments(env, hash, c"[]", &[mask], ne)?;
    let copy = send_with_arguments(env, copy, c"freeze", &[], ne)?;
    let state = interrupts(unsafe { nat_rust_thread_current() });
    let _locked = Locked::new(state.lock);
    state.masks.push(copy);
    Ok(Value::NIL)
}

// Popping a :never frame can make queued exceptions deliverable.
fn pop_interrupt_mask(env: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let thread = unsafe { nat_rust_thread_current() };
    {
        let state = interrupts(thread);
        let _locked = Locked::new(state.lock);
        if state.masks.length == 0 {
            return Ok(Value::NIL);
        }
        state.masks.length = state.masks.length.wrapping_sub(1);
    }
    deliver_pending(env, thread, Checkpoint::Blocking, ne)?;
    Ok(Value::NIL)
}

fn monotonic_now() -> Timespec {
    let mut now = Timespec { seconds: 0, nanoseconds: 0 };
    unsafe { clock_gettime(CLOCK_MONOTONIC, &mut now) };
    now
}

// Sleeps the current thread until woken, interrupted, or `timeout` seconds
// pass (forever when negative), and returns the whole seconds slept. Queued
// interrupts are delivered before waiting, under the sleep lock so a raise
// can't slip in unnoticed, and again after waking.
pub(crate) fn sleep(env: *mut c_void, timeout: f64, mutex: Value, ne: Ne) -> RubyResult<Value> {
    let begin = monotonic_now();
    let thread = unsafe { nat_rust_thread_current() };
    interrupts(thread).wakeup = false;
    if !mutex.is_nil() {
        unlock_mutex(env, mutex, ne)?;
    }
    {
        let state = interrupts(thread);
        let _locked = Locked::new(state.sleep_lock);
        deliver_pending(env, thread, Checkpoint::Blocking, ne)?;
        if !state.wakeup {
            let _sleeping = Sleeping::start();
            if timeout < 0.0 {
                unsafe { pthread_cond_wait(state.sleep_cond, state.sleep_lock) };
            } else {
                let mut deadline = Timespec { seconds: 0, nanoseconds: 0 };
                unsafe { clock_gettime(CLOCK_REALTIME, &mut deadline) };
                let whole = timeout as i64;
                let fraction = ((timeout - whole as f64) * 1_000_000_000.0) as i64;
                let mut nanoseconds = (deadline.nanoseconds as i64).wrapping_add(fraction);
                let mut seconds = deadline.seconds.wrapping_add(whole);
                if nanoseconds >= 1_000_000_000 {
                    nanoseconds = nanoseconds.wrapping_sub(1_000_000_000);
                    seconds = seconds.wrapping_add(1);
                }
                deadline.seconds = seconds;
                deadline.nanoseconds = nanoseconds as core::ffi::c_long;
                unsafe { pthread_cond_timedwait(state.sleep_cond, state.sleep_lock, &deadline) };
            }
        }
        state.wakeup = false;
    }
    deliver_pending(env, thread, Checkpoint::Blocking, ne)?;
    let end = monotonic_now();
    let mut elapsed = end.seconds.wrapping_sub(begin.seconds);
    if end.nanoseconds < begin.nanoseconds {
        elapsed = elapsed.wrapping_sub(1);
    }
    Ok(Value::from_fixnum(elapsed))
}

rust_method!(nat_rust_thread_raise, |env, thread, args, _, _, ne| thread_raise(env, thread, args, ne));
rust_method!(nat_rust_thread_kill, |env, thread, _, _, _, ne| thread_kill(env, thread, ne));
rust_method!(nat_rust_thread_wakeup, |env, thread, _, _, _, ne| thread_wakeup(env, thread, ne));
rust_method!(nat_rust_thread_run, |env, thread, _, _, _, ne| thread_wakeup(env, thread, ne).map(|_| Value::NIL));
rust_method!(nat_rust_thread_pending_interrupt_p, |env, thread, args, _, _, ne| {
    let class = if args.len() > 0 { Some(args.get(0)) } else { None };
    pending_interrupt(env, thread, class, ne).map(Value::from_bool)
});
rust_method!(nat_rust_thread_exit, |env, _, _, _, _, ne| thread_kill(env, unsafe { nat_rust_thread_current() }, ne));
rust_method!(nat_rust_thread_class_kill, |env, _, args, _, _, ne| {
    let thread = args.get(0);
    if !unsafe { crate::object::is_thread(thread) } {
        let message = crate::format_start(c"wrong argument type ", ne)?;
        let class = send_with_arguments(env, thread, c"class", &[], ne)?;
        send_with_arguments(env, message, c"<<", &[send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected VM/thread)", ne)?], ne)?;
        let error = top_level_constant(env, c"TypeError", ne)?;
        let exception = send_with_arguments(env, error, c"new", &[message], ne)?;
        return raise_value(env, exception, ne);
    }
    thread_kill(env, thread, ne)
});
rust_method!(nat_rust_thread_pass, |env, _, _, _, _, ne| {
    deliver_pending(env, unsafe { nat_rust_thread_current() }, Checkpoint::NonBlocking, ne)?;
    unsafe { sched_yield() };
    Ok(Value::NIL)
});

extern "C" {
    fn sched_yield() -> c_int;
}

crate::rust_call::rust_call!(nat_rust_thread_push_interrupt_mask, |env, _, args, ne| push_interrupt_mask(env, args.get(0), ne));
crate::rust_call::rust_call!(nat_rust_thread_pop_interrupt_mask, |env, _, _, ne| pop_interrupt_mask(env, ne));
crate::rust_call::rust_call!(nat_rust_thread_deliver_blocking_pending, |env, _, _, ne| {
    deliver_pending(env, unsafe { nat_rust_thread_current() }, Checkpoint::Blocking, ne).map(|_| Value::NIL)
});

/// Delivers the current thread's pending interrupts for native checkpoints.
///
/// # Safety
///
/// The environment is live and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_deliver_pending(
    env: *mut c_void, checkpoint: Checkpoint, ne: Ne, payload: *mut u64,
) -> Status {
    let outcome = deliver_pending(env, unsafe { nat_rust_thread_current() }, checkpoint, ne).map(|_| Value::NIL);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// Sleeps the current thread for native callers (Kernel#sleep, Mutex#sleep).
///
/// # Safety
///
/// The environment and mutex (or nil) are live and both outcome slots are
/// writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_sleep(
    env: *mut c_void, timeout: f64, mutex: Value, ne: Ne, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(sleep(env, timeout, mutex, ne), payload) }
}

// A Thread::Mutex is an object header, this state, and the pthread mutex
// that `lock` points to. Rust lays the object out itself; there's no C++
// class. The owner fields change only in record_owner and release, which
// also keep the owning thread's mutex set in step.
#[repr(C)]
struct MutexState {
    lock: *mut c_void,
    thread: Value,
    fiber: Value,
}

const MUTEX_STATE_OFFSET: usize = 48;
const MUTEX_LOCK_OFFSET: usize = MUTEX_STATE_OFFSET + core::mem::size_of::<MutexState>();
// thread_object.cpp checks that pthread_mutex_t fits.
const PTHREAD_MUTEX_SIZE: usize = 64;
const MUTEX_SIZE: usize = MUTEX_LOCK_OFFSET + PTHREAD_MUTEX_SIZE;
const THREAD_MUTEX: c_int = 37;

/// Thread::Mutex.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_mutex(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn pthread_mutex_init(mutex: *mut c_void, attributes: *const c_void) -> c_int;
    }
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, THREAD_MUTEX, MUTEX_SIZE, native_exception).map(|cell| {
        let mutex = Value::from_bits(cell as u64);
        let lock = cell.cast::<u8>().wrapping_add(MUTEX_LOCK_OFFSET).cast::<c_void>();
        unsafe { pthread_mutex_init(lock, core::ptr::null()) };
        mutex_state(mutex).lock = lock;
        mutex
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_mutex_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = mutex_state(Value::from_bits(object as u64));
    let status = unsafe { crate::nat_rust_visit_value(visitor, state.thread, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { crate::nat_rust_visit_value(visitor, state.fiber, native_exception, payload) }
}

/// Releases a mutex held by a dying thread without the owner checks.
///
/// # Safety
///
/// `mutex` must be a live Thread::Mutex.
#[no_mangle]
unsafe extern "C" fn nat_rust_mutex_unlock_without_checks(mutex: Value) {
    unsafe { pthread_mutex_unlock(mutex_state(mutex).lock) };
}

fn record_owner(mutex: Value) {
    let _lock = crate::gc::GcLock::new();
    let state = mutex_state(mutex);
    state.thread = unsafe { nat_rust_thread_current() };
    unsafe { nat_rust_thread_add_mutex(state.thread, mutex) };
    state.fiber = unsafe { nat_rust_fiber_current() };
}

fn release(mutex: Value) {
    let _lock = crate::gc::GcLock::new();
    let state = mutex_state(mutex);
    unsafe { pthread_mutex_unlock(state.lock) };
    if state.thread.to_bits() != 0 {
        unsafe { nat_rust_thread_remove_mutex(state.thread, mutex) };
    }
    state.thread = Value::from_bits(0);
    state.fiber = Value::from_bits(0);
}

extern "C" {
    fn pthread_mutex_trylock(mutex: *mut c_void) -> c_int;
    fn nanosleep(request: *const Timespec, remaining: *mut Timespec) -> c_int;
}

/// Sleeps for 0.1ms, for loops that wait on another thread.
pub(crate) fn pause_briefly() {
    unsafe { nanosleep(&Timespec { seconds: 0, nanoseconds: 100_000 }, core::ptr::null_mut()) };
}

fn mutex_state(mutex: Value) -> &'static mut MutexState {
    unsafe { &mut *mutex_state_address(mutex) }
}

fn try_lock(mutex: Value) -> bool {
    if unsafe { pthread_mutex_trylock(mutex_state(mutex).lock) } != 0 {
        return false;
    }
    record_owner(mutex);
    true
}

fn is_locked(mutex: Value) -> bool {
    let lock = mutex_state(mutex).lock;
    if unsafe { pthread_mutex_trylock(lock) } == 0 {
        unsafe { pthread_mutex_unlock(lock) };
        return false;
    }
    true
}

fn is_owned(mutex: Value) -> bool {
    let state = mutex_state(mutex);
    is_locked(mutex)
        && state.thread.to_bits() == unsafe { nat_rust_thread_current() }.to_bits()
        && state.fiber.to_bits() == unsafe { nat_rust_fiber_current() }.to_bits()
}

fn pause() {
    let request = Timespec { seconds: 0, nanoseconds: 100_000 };
    unsafe { nanosleep(&request, core::ptr::null_mut()) };
}

// Mutex#lock is a blocking primitive, so waiting delivers :on_blocking
// interrupts too. Reacquiring after Mutex#sleep is uninterruptible, since an
// exception may already be unwinding.
fn lock_mutex(env: *mut c_void, mutex: Value, interruptible: bool, ne: Ne) -> RubyResult<Value> {
    if try_lock(mutex) {
        return Ok(mutex);
    }
    let current = unsafe { nat_rust_thread_current() };
    if mutex_state(mutex).thread.to_bits() == current.to_bits() {
        return integer_error(env, c"ThreadError", c"deadlock; recursive locking", ne);
    }
    let _sleeping = Sleeping::start();
    while !try_lock(mutex) {
        if interruptible {
            deliver_pending(env, current, Checkpoint::Blocking, ne)?;
        }
        pause();
    }
    Ok(mutex)
}

fn unlock_mutex(env: *mut c_void, mutex: Value, ne: Ne) -> RubyResult<Value> {
    let owner = mutex_state(mutex).thread;
    let owner_dead = owner.to_bits() != 0 && !owner.is_nil() && is_dead(owner);
    if !is_locked(mutex) || owner_dead {
        return integer_error(env, c"ThreadError", c"Attempt to unlock a mutex which is not locked", ne);
    }
    if owner.to_bits() != 0 && !owner.is_nil() && owner.to_bits() != unsafe { nat_rust_thread_current() }.to_bits() {
        return integer_error(env, c"ThreadError", c"Attempt to unlock a mutex which is locked by another thread/fiber", ne);
    }
    release(mutex);
    Ok(mutex)
}

// Reacquires the mutex on every exit from Mutex#sleep, including an
// exception unwinding through it.
struct Reacquire(Value);

impl Drop for Reacquire {
    fn drop(&mut self) {
        if !is_owned(self.0) && !try_lock(self.0) {
            // Waiting for a mutex counts as sleeping, so Thread#status
            // reads "sleep" for anyone waiting on this thread.
            let _sleeping = Sleeping::start();
            while !try_lock(self.0) {
                pause();
            }
        }
    }
}

fn mutex_sleep(env: *mut c_void, mutex: Value, timeout: Option<Value>, ne: Ne) -> RubyResult<Value> {
    let thread = unsafe { nat_rust_thread_current() };
    let Some(timeout) = timeout.filter(|timeout| !timeout.is_nil()) else {
        let reacquire = Reacquire(mutex);
        sleep(env, -1.0, mutex, ne)?;
        drop(reacquire);
        deliver_pending(env, thread, Checkpoint::Blocking, ne)?;
        return Ok(mutex);
    };
    let numeric = top_level_constant(env, c"Numeric", ne)?;
    if send_with_arguments(env, timeout, c"is_a?", &[numeric], ne)?.is_truthy()
        && send_with_arguments(env, timeout, c"negative?", &[], ne)?.is_truthy()
    {
        return integer_error(env, c"ArgumentError", c"time interval must not be negative", ne);
    }
    let whole = coerce_value(env, timeout, ValueConversion::Integer, ne)?.as_fixnum().unwrap_or(i64::MAX);
    if whole < 0 {
        return integer_error(env, c"ArgumentError", c"timeout must be positive", ne);
    }
    let float = top_level_constant(env, c"Float", ne)?;
    let seconds = if send_with_arguments(env, timeout, c"is_a?", &[float], ne)?.is_truthy() {
        crate::numeric_double(env, timeout, ne)?
    } else {
        whole as f64
    };
    let reacquire = Reacquire(mutex);
    sleep(env, seconds, mutex, ne)?;
    drop(reacquire);
    deliver_pending(env, thread, Checkpoint::Blocking, ne)?;
    Ok(Value::from_fixnum(whole))
}

// Releases the mutex when Mutex#synchronize's block finishes or unwinds.
struct Unlock {
    env: *mut c_void,
    mutex: Value,
    ne: Ne,
}

impl Drop for Unlock {
    fn drop(&mut self) {
        if is_owned(self.mutex) {
            let _ = unlock_mutex(self.env, self.mutex, self.ne);
        }
    }
}

fn synchronize(env: *mut c_void, mutex: Value, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"ThreadError", c"must be called with a block", ne);
    }
    lock_mutex(env, mutex, true, ne)?;
    let _unlock = Unlock { env, mutex, ne };
    // A Thread#raise that landed outside any blocking call surfaces here.
    deliver_pending(env, unsafe { nat_rust_thread_current() }, Checkpoint::NonBlocking, ne)?;
    let mut block = unsafe { crate::Block::new(env, block, ne) };
    block.run(&[])
}

rust_method!(nat_rust_mutex_lock, |env, mutex, _, _, _, ne| lock_mutex(env, mutex, true, ne));
rust_method!(nat_rust_mutex_locked_p, |_, mutex, _, _, _, _| Ok(Value::from_bool(is_locked(mutex))));
rust_method!(nat_rust_mutex_owned_p, |_, mutex, _, _, _, _| Ok(Value::from_bool(is_owned(mutex))));
rust_method!(nat_rust_mutex_sleep, |env, mutex, args, _, _, ne| {
    mutex_sleep(env, mutex, if args.len() > 0 { Some(args.get(0)) } else { None }, ne)
});
rust_method!(nat_rust_mutex_synchronize, |env, mutex, _, _, block, ne| synchronize(env, mutex, block, ne));
rust_method!(nat_rust_mutex_try_lock, |_, mutex, _, _, _, _| Ok(Value::from_bool(try_lock(mutex))));
rust_method!(nat_rust_mutex_unlock_method, |env, mutex, _, _, _, ne| unlock_mutex(env, mutex, ne));

// Thread.abort_on_exception and Thread.report_on_exception, the defaults for
// new threads.
static mut GLOBAL_ABORT_ON_EXCEPTION: bool = false;
static mut DEFAULT_REPORT_ON_EXCEPTION: bool = true;


/// # Safety
///
/// Reads a process-wide flag.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_global_abort_on_exception() -> bool {
    unsafe { GLOBAL_ABORT_ON_EXCEPTION }
}

/// # Safety
///
/// Reads a process-wide flag.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_default_report_on_exception() -> bool {
    unsafe { DEFAULT_REPORT_ON_EXCEPTION }
}

fn thread_join(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<Value> {
    if thread.to_bits() == unsafe { nat_rust_thread_current() }.to_bits() {
        return integer_error(env, c"ThreadError", c"Target thread must not be current thread", ne);
    }
    if unsafe { nat_rust_thread_is_main(thread) } {
        return integer_error(env, c"ThreadError", c"Target thread must not be main thread", ne);
    }
    unsafe { nat_rust_thread_join_native(thread) };
    let terminal = unsafe { crate::thread_object::thread_terminal_exception(thread) };
    if !terminal.is_nil() {
        return raise_value(env, terminal, ne);
    }
    Ok(thread)
}

rust_method!(nat_rust_thread_global_abort_on_exception_method, |_, _, _, _, _, _| {
    Ok(Value::from_bool(unsafe { GLOBAL_ABORT_ON_EXCEPTION }))
});
rust_method!(nat_rust_thread_set_global_abort_on_exception, |_, _, args, _, _, _| {
    unsafe { GLOBAL_ABORT_ON_EXCEPTION = args.get(0).is_truthy() };
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_default_report_on_exception_method, |_, _, _, _, _, _| {
    Ok(Value::from_bool(unsafe { DEFAULT_REPORT_ON_EXCEPTION }))
});
rust_method!(nat_rust_thread_set_default_report_on_exception, |_, _, args, _, _, _| {
    unsafe { DEFAULT_REPORT_ON_EXCEPTION = args.get(0).is_truthy() };
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_current_method, |_, _, _, _, _, _| Ok(unsafe { nat_rust_thread_current() }));
rust_method!(nat_rust_thread_main_method, |_, _, _, _, _, _| Ok(unsafe { nat_rust_thread_main() }));
rust_method!(nat_rust_thread_stop, |env, _, _, _, _, ne| sleep(env, -1.0, Value::NIL, ne).map(|_| Value::NIL));
rust_method!(nat_rust_thread_join, |env, thread, _, _, _, ne| thread_join(env, thread, ne));
rust_method!(nat_rust_thread_value_method, |env, thread, _, _, _, ne| {
    thread_join(env, thread, ne)?;
    Ok(unsafe { nat_rust_thread_value(thread) })
});

crate::rust_method::rust_method!(nat_rust_thread_list, |_, _, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    let count = unsafe { nat_rust_thread_list_size() };
    let (handle, result) = crate::array_object::ArrayHandle::create(count, ne)?;
    let mut index = 0;
    while index < count {
        let thread = unsafe { nat_rust_thread_list_at(index) };
        if !matches!(unsafe { nat_rust_thread_status(thread) }, DEAD | DEAD_BY_EXCEPTION) {
            unsafe { handle.push_locked(thread) };
        }
        index = index.wrapping_add(1);
    }
    Ok(result)
});

unsafe fn mutex_state_address(mutex: Value) -> *mut MutexState {
    (mutex.to_bits() as *const u8).wrapping_add(MUTEX_STATE_OFFSET) as *mut MutexState
}

// object_layout.cpp checks this offset.
pub(crate) unsafe fn thread_terminal_exception(thread: Value) -> Value {
    unsafe { let exception = *((thread.to_bits() as *const u8).wrapping_add(THREAD_TERMINAL_EXCEPTION_OFFSET) as *const u64); if exception == 0 { Value::NIL } else { Value::from_bits(exception) } }
}

// object_layout.cpp checks this offset.
const THREAD_TERMINAL_EXCEPTION_OFFSET: usize = 80;

/// A Thread's fields after the object header.
#[repr(C)]
pub(crate) struct ThreadData {
    args: crate::array_storage::ArrayStorage,
    block: *mut c_void,
    terminal_exception: core::sync::atomic::AtomicU64,
    native_thread_handle: usize,
    thread_started: bool,
    detached: bool,
    value: Value,
    has_value: bool,
    main_fiber: *mut c_void,
    pub(crate) current_fiber: *mut c_void,
    status: core::sync::atomic::AtomicU32,
    joined: core::sync::atomic::AtomicBool,
    pub(crate) group: *mut c_void,
    attributes: ThreadAttributes,
    pub(crate) start_of_stack: *mut c_void,
    end_of_stack: *mut c_void,
    // Native handles, locks, and saved registers (src/thread_platform.c).
    platform: *mut c_void,
    suspend_status: core::sync::atomic::AtomicU32,
    sleeping: bool,
    mutexes: crate::array_storage::ArrayStorage,
    pub(crate) fiber_scheduler: Value,
    interrupts: ThreadInterrupts,
}

const THREAD_DATA_OFFSET: usize = 48;
const STATUS_CREATED: u32 = 0;
const STATUS_ACTIVE: u32 = 1;
const STATUS_ABORTING: u32 = 2;
const _: () = assert!(
    core::mem::offset_of!(ThreadData, group) == 96
        && core::mem::offset_of!(ThreadData, sleeping) == 180
        && core::mem::offset_of!(ThreadData, fiber_scheduler) == 208
);

impl ThreadData {
    pub(crate) fn main_fiber(&self) -> *mut c_void {
        self.main_fiber
    }
}

pub(crate) fn thread_data(thread: Value) -> *mut ThreadData {
    (thread.to_bits() as *mut u8).wrapping_add(THREAD_DATA_OFFSET).cast()
}

unsafe fn nat_rust_thread_attributes(thread: Value) -> *mut ThreadAttributes {
    unsafe { core::ptr::addr_of_mut!((*thread_data(thread)).attributes) }
}

unsafe fn nat_rust_thread_set_aborting(thread: Value) {
    unsafe { (*thread_data(thread)).status.swap(STATUS_ABORTING, core::sync::atomic::Ordering::SeqCst) };
}

unsafe fn nat_rust_thread_set_terminal_exception(thread: Value, exception: Value) {
    let bits = if exception.is_nil() { 0 } else { exception.to_bits() };
    unsafe { (*thread_data(thread)).terminal_exception.swap(bits, core::sync::atomic::Ordering::SeqCst) };
}

// RUN, SLEEP, ABORTING, DEAD, or DEAD_BY_EXCEPTION for Thread#status.
unsafe fn nat_rust_thread_status(thread: Value) -> u8 {
    let data = unsafe { &*thread_data(thread) };
    // Atomic load/store can panic on bad orderings; fetch_add(0) and swap can't.
    match data.status.fetch_add(0, core::sync::atomic::Ordering::SeqCst) {
        STATUS_CREATED => 0,
        STATUS_ACTIVE => u8::from(data.sleeping),
        STATUS_ABORTING => if data.sleeping { 1 } else { 2 },
        _ => if data.terminal_exception.fetch_add(0, core::sync::atomic::Ordering::SeqCst) != 0 { 4 } else { 3 },
    }
}

/// Marks the current thread as sleeping (or not) for Thread#status.
///
/// # Safety
///
/// The current thread must be set up.
pub(crate) unsafe fn nat_rust_thread_set_sleeping(sleeping: bool) {
    unsafe { (*thread_data(nat_rust_thread_current())).sleeping = sleeping };
}

static mut THREAD_LIST: crate::array_storage::ArrayStorage = crate::array_storage::ArrayStorage::empty();

/// The live threads. C++ adds and removes them under the GC lock.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_registry() -> *mut crate::array_storage::ArrayStorage {
    core::ptr::addr_of_mut!(THREAD_LIST)
}

unsafe fn nat_rust_thread_list_size() -> usize {
    unsafe { (*nat_rust_thread_registry()).len() }
}

unsafe fn nat_rust_thread_list_at(index: usize) -> Value {
    unsafe { (*nat_rust_thread_registry()).get(index).unwrap_or(Value::NIL) }
}

/// The current thread's running fiber, or null before threads are set up.
pub(crate) fn current_fiber() -> *mut c_void {
    let thread = unsafe { nat_rust_thread_current() };
    if thread.to_bits() == 0 {
        return core::ptr::null_mut();
    }
    unsafe { (*thread_data(thread)).current_fiber }
}

// A non-blocking pipe that wakes threads blocked in select: IO waits watch
// the read end, and wake_all writes a byte to the write end.
static WAKE_PIPE_READ: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);
static WAKE_PIPE_WRITE: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);

extern "C" {
    fn pipe(fds: *mut core::ffi::c_int) -> core::ffi::c_int;
    fn fcntl(fd: core::ffi::c_int, command: core::ffi::c_int, ...) -> core::ffi::c_int;
    fn read(fd: core::ffi::c_int, buffer: *mut c_void, count: usize) -> isize;
    fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
}

/// Creates the wake pipe, raising SystemCallError if that fails.
///
/// # Safety
///
/// `env` is a live frame and the outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_setup_wake_pipe(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    const F_SETFD: core::ffi::c_int = 2;
    const F_SETFL: core::ffi::c_int = 4;
    const FD_CLOEXEC: core::ffi::c_int = 1;
    let mut fds = [-1 as core::ffi::c_int; 2];
    let created = unsafe { pipe(fds.as_mut_ptr()) } == 0;
    let [read_end, write_end] = fds;
    let configured = created
        && unsafe {
            fcntl(read_end, F_SETFL, crate::io_object::O_NONBLOCK) != -1
                && fcntl(write_end, F_SETFL, crate::io_object::O_NONBLOCK) != -1
                && fcntl(read_end, F_SETFD, FD_CLOEXEC) != -1
                && fcntl(write_end, F_SETFD, FD_CLOEXEC) != -1
        };
    if !configured {
        return unsafe { crate::write_outcome(crate::ext::raise_errno::<u64>(env, native_exception), payload) };
    }
    WAKE_PIPE_READ.swap(read_end, core::sync::atomic::Ordering::SeqCst);
    WAKE_PIPE_WRITE.swap(write_end, core::sync::atomic::Ordering::SeqCst);
    Status::Ok
}

pub(crate) fn nat_rust_thread_wake_pipe() -> core::ffi::c_int {
    WAKE_PIPE_READ.fetch_add(0, core::sync::atomic::Ordering::SeqCst)
}

/// Wakes every thread blocked waiting on IO.
pub(crate) fn nat_rust_thread_wake_all() {
    let fd = WAKE_PIPE_WRITE.fetch_add(0, core::sync::atomic::Ordering::SeqCst);
    unsafe { write(fd, b"!".as_ptr().cast(), 1) };
}

/// Drains the wake pipe.
pub(crate) fn nat_rust_thread_clear_wake_pipe() {
    let fd = nat_rust_thread_wake_pipe();
    let mut buffer = [0u8; 8];
    while unsafe { read(fd, buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
}

unsafe fn nat_rust_fiber_current() -> Value {
    Value::from_bits(current_fiber() as u64)
}

// The value the thread's block returned, or nil while it runs.
unsafe fn nat_rust_thread_value(thread: Value) -> Value {
    let data = unsafe { &*thread_data(thread) };
    if data.has_value { data.value } else { Value::NIL }
}

// Records a Mutex the thread holds, so it can be released when the thread
// dies.
unsafe fn nat_rust_thread_add_mutex(thread: Value, mutex: Value) {
    let _lock = crate::gc::GcLock::new();
    let mutexes = unsafe { &mut (*thread_data(thread)).mutexes };
    let mut index = 0;
    while let Some(existing) = mutexes.get(index) {
        if existing.to_bits() == mutex.to_bits() {
            return;
        }
        index = index.wrapping_add(1);
    }
    mutexes.push(mutex);
}

unsafe fn nat_rust_thread_remove_mutex(thread: Value, mutex: Value) {
    let _lock = crate::gc::GcLock::new();
    let mutexes = unsafe { &mut (*thread_data(thread)).mutexes };
    let mut removed = false;
    mutexes.retain(|existing| {
        if !removed && existing.to_bits() == mutex.to_bits() {
            removed = true;
            return false;
        }
        true
    });
}

pub(crate) fn current_fiber_value() -> Value {
    Value::from_bits(current_fiber() as u64)
}

// object_layout.cpp checks this offset.
const FIBER_THREAD_STORAGE_OFFSET: usize = 144;

// The thread's fiber-local storage Hash, creating it when `create` is set.
// Null when the thread has no current fiber or no storage yet.
unsafe fn nat_rust_thread_storage(thread: Value, create: bool) -> *mut c_void {
    let fiber = unsafe { (*thread_data(thread)).current_fiber };
    if fiber.is_null() {
        return core::ptr::null_mut();
    }
    let slot = fiber.cast::<u8>().wrapping_add(FIBER_THREAD_STORAGE_OFFSET).cast::<*mut c_void>();
    if create && unsafe { slot.read() }.is_null() {
        let _lock = crate::gc::GcLock::new();
        if let Ok(hash) = crate::hash_object::create_hash(core::ptr::null_mut()) {
            unsafe { slot.write(hash.to_bits() as *mut c_void) };
        }
    }
    unsafe { slot.read() }
}

static MAIN_THREAD: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Records the main thread. C++ calls this once at startup.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_set_main(thread: *mut c_void) {
    MAIN_THREAD.swap(thread as u64, core::sync::atomic::Ordering::SeqCst);
}

/// The main thread, or null before startup creates it.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_main_pointer() -> *mut c_void {
    MAIN_THREAD.fetch_add(0, core::sync::atomic::Ordering::SeqCst) as *mut c_void
}

unsafe fn nat_rust_thread_main() -> Value {
    Value::from_bits(nat_rust_thread_main_pointer() as u64)
}

unsafe fn nat_rust_thread_is_main(thread: Value) -> bool {
    thread.to_bits() == nat_rust_thread_main_pointer() as u64
}

unsafe fn nat_rust_exception_set_cause(exception: Value, cause: Value) {
    crate::exception_object::set_cause(exception, cause);
}

extern "C" {
    fn nat_rust_thread_group_add_default(env: *mut c_void, thread: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn pthread_create(
        thread: *mut usize, attributes: *const c_void, entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void, argument: *mut c_void,
    ) -> c_int;
}

const STATUS_DEAD: u32 = 3;

fn add_to_list(thread: Value) {
    let _lock = crate::gc::GcLock::new();
    unsafe { (*nat_rust_thread_registry()).push(thread) };
}

fn remove_from_list(thread: Value) {
    let _lock = crate::gc::GcLock::new();
    let mut removed = false;
    unsafe { &mut *nat_rust_thread_registry() }.retain(|existing| {
        if !removed && existing.to_bits() == thread.to_bits() {
            removed = true;
            return false;
        }
        true
    });
}

// Reports an exception that ended the thread and parks it for Thread#join
// and Thread#value. With abort_on_exception, the main thread re-raises it.
unsafe fn finish_with_exception(env: *mut c_void, thread: Value, exception: u64, ne: *mut c_void) {
    let exception = Value::from_bits(exception);
    if unsafe { nat_rust_thread_is_kill_exception(exception) } {
        // Thread#kill unwound the thread. An exception that was pending
        // when the kill arrived can no longer abort the program, but it is
        // still reported and Thread#join raises it.
        let cause = crate::exception_object::exception_cause(exception);
        if cause.is_nil() {
            unsafe { nat_rust_thread_set_terminal_exception(thread, Value::NIL) };
        } else {
            unsafe { nat_rust_thread_set_terminal_exception(thread, cause) };
            let _ = crate::top_level::handle_top_level_exception(env, cause, false, ne);
        }
        return;
    }
    unsafe { nat_rust_thread_set_terminal_exception(thread, exception) };
    let _ = crate::top_level::handle_top_level_exception(env, exception, false, ne);
    if attributes(thread).abort_on_exception || unsafe { nat_rust_thread_global_abort_on_exception() } {
        let _ = crate::send_with_arguments(env, unsafe { nat_rust_thread_main() }, c"raise", &[exception], ne);
    }
}

// The body of a new native thread: runs the Thread's block, records how it
// ended, and leaves the thread registry.
unsafe extern "C" fn thread_entry(argument: *mut c_void) -> *mut c_void {
    let thread = Value::from_bits(argument as u64);
    unsafe { attach_native(thread) };
    let mut env = crate::env::StackEnv::detached();
    let env = core::ptr::addr_of_mut!(env).cast::<c_void>();
    // A zeroed std::exception_ptr is empty.
    let mut native_exception: u64 = 0;
    let ne = core::ptr::addr_of_mut!(native_exception).cast::<c_void>();

    // Active means the thread can handle anything its block throws.
    let data = unsafe { &mut *thread_data(thread) };
    data.status.swap(STATUS_ACTIVE, core::sync::atomic::Ordering::SeqCst);

    let outcome = (|| {
        let frame = crate::fiber_object::push_storage(&data.args, ne)?;
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut payload = 0;
        let status = unsafe {
            crate::block::nat_rust_run_block_checked(
                data.block, env, core::ptr::addr_of_mut!(args).cast(), core::ptr::null_mut(), Value::NIL, false, ne, &mut payload,
            )
        };
        crate::read_value_outcome(status, payload)
    })();
    match outcome {
        Ok(value) => {
            // A kill that arrived after the last checkpoint isn't delivered,
            // so the joiner doesn't see it.
            let terminal = unsafe { thread_terminal_exception(thread) };
            if !terminal.is_nil() && unsafe { nat_rust_thread_is_kill_exception(terminal) } {
                unsafe { nat_rust_thread_set_terminal_exception(thread, Value::NIL) };
            }
            data.value = value;
            data.has_value = true;
        }
        Err(exit) => {
            let exception = crate::fiber_object::root_exit_exception(env, exit, ne);
            unsafe { finish_with_exception(env, thread, exception, ne) };
        }
    }

    let _lock = crate::gc::GcLock::new();
    let mut index = 0;
    while let Some(mutex) = data.mutexes.get(index) {
        unsafe { nat_rust_mutex_unlock_without_checks(mutex) };
        index = index.wrapping_add(1);
    }
    // The shutdown waiter must not see an empty registry while this thread
    // still touches runtime mutexes.
    data.status.swap(STATUS_DEAD, core::sync::atomic::Ordering::SeqCst);
    remove_from_list(thread);
    core::ptr::null_mut()
}

fn thread_error<T>(env: *mut c_void, message: &[u8], ne: *mut c_void) -> RubyResult<T> {
    crate::errors::raise(env, c"ThreadError", &[crate::errors::Part::Text(message)], ne)
}

fn initialize(env: *mut c_void, thread: Value, args: crate::rust_method::MethodArgs, block: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let data = unsafe { &mut *thread_data(thread) };
    if unsafe { nat_rust_thread_is_main(thread) } || !data.block.is_null() {
        return thread_error(env, b"already initialized", ne);
    }
    if block.is_null() {
        return thread_error(env, b"must be called with a block", ne);
    }
    let mut payload = 0;
    crate::read_outcome(unsafe { nat_rust_thread_group_add_default(env, thread, ne, &mut payload) }, payload)?;
    add_to_list(thread);

    // From here on, allocating a collected object would deadlock: the
    // collector sees this thread in the registry and waits for it to run
    // and then suspend.
    let (values, count) = args.values();
    let mut index = 0;
    while index < count {
        data.args.push(unsafe { values.add(index).read() });
        index = index.wrapping_add(1);
    }
    data.block = block;
    // The dynamic caller link belongs to the parent thread's stack.
    unsafe { crate::block::set_block_calling_env(block, core::ptr::null_mut()) };
    let (file, line) = unsafe { crate::env::env_location(env) };
    let attributes = attributes(thread);
    attributes.file = file;
    attributes.line = line;
    attributes.report_on_exception = unsafe { nat_rust_thread_default_report_on_exception() };

    let error = unsafe { pthread_create(&mut data.native_thread_handle, core::ptr::null(), thread_entry, thread.to_bits() as *mut c_void) };
    if error != 0 {
        return crate::errors::raise_errno_code(env, error, ne);
    }
    data.thread_started = true;
    Ok(thread)
}

rust_method!(nat_rust_thread_initialize, |env, thread, args, _, block, ne| initialize(env, thread, args, block, ne));

pub(crate) fn current_thread_value() -> Value {
    unsafe { nat_rust_thread_current() }
}

pub(crate) fn is_main_thread(thread: Value) -> bool {
    unsafe { nat_rust_thread_is_main(thread) }
}

/// Whether the thread prints an exception that ends it.
pub(crate) fn reports_exceptions(thread: Value) -> bool {
    attributes(thread).report_on_exception
}

extern "C" {
    fn nat_thread_platform_create() -> *mut c_void;
    fn nat_thread_platform_destroy(platform: *mut c_void);
    fn nat_thread_platform_interrupt_mutex(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_sleep_mutex(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_sleep_cond(platform: *mut c_void) -> *mut c_void;
    fn nat_thread_platform_attach(platform: *mut c_void, current_exception: *mut *mut c_void);
    fn nat_thread_platform_saved_state(platform: *mut c_void, start: *mut *mut c_void, end: *mut *mut c_void, exception: *mut *mut c_void);
    fn nat_thread_platform_suspend(platform: *mut c_void, handle: usize, suspend_status: *mut u32);
    fn nat_thread_platform_resume(platform: *mut c_void, handle: usize, suspend_status: *mut u32);
    fn nat_thread_current_stack(start: *mut *mut c_void, end: *mut *mut c_void);
    fn nat_install_signal_handlers();
    fn nat_rust_set_thread_current(thread: Value);
    fn nat_rust_thread_current_exception_slot() -> *mut *mut c_void;
    fn nat_gc_scan_memory(visitor: *mut c_void, start: *const c_void, end: *const c_void, fake_stack: *mut c_void);
    fn pthread_join(thread: usize, result: *mut *mut c_void) -> c_int;
    fn pthread_detach(thread: usize) -> c_int;
    fn getpid() -> c_int;
    fn free(pointer: *mut c_void);
}

const THREAD_SIZE: usize = THREAD_DATA_OFFSET + core::mem::size_of::<ThreadData>();
const SUSPEND_LAUNCHING: u32 = 0;
const SUSPEND_RUNNING: u32 = 1;
const SUSPEND_SUSPENDED: u32 = 2;

fn read_atomic(value: &core::sync::atomic::AtomicU32) -> u32 {
    value.fetch_add(0, core::sync::atomic::Ordering::SeqCst)
}

fn write_atomic(value: &core::sync::atomic::AtomicU32, new: u32) {
    value.swap(new, core::sync::atomic::Ordering::SeqCst);
}

/// A new, unstarted Thread of class `klass`.
pub(crate) fn create_thread(klass: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let platform = unsafe { nat_thread_platform_create() };
    if platform.is_null() {
        return crate::errors::raise(core::ptr::null_mut(), c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")], ne);
    }
    let cell = match crate::object::allocate_object(klass, crate::object::THREAD, THREAD_SIZE, ne) {
        Ok(cell) => cell,
        Err(exit) => {
            unsafe { nat_thread_platform_destroy(platform) };
            return Err(exit);
        }
    };
    let empty = || ValueList { data: core::ptr::null_mut(), length: 0, capacity: 0 };
    unsafe {
        cell.wrapping_add(THREAD_DATA_OFFSET).cast::<ThreadData>().write(ThreadData {
            args: crate::array_storage::ArrayStorage::empty(),
            block: core::ptr::null_mut(),
            terminal_exception: core::sync::atomic::AtomicU64::new(0),
            native_thread_handle: 0,
            thread_started: false,
            detached: false,
            value: Value::NIL,
            has_value: false,
            main_fiber: core::ptr::null_mut(),
            current_fiber: core::ptr::null_mut(),
            status: core::sync::atomic::AtomicU32::new(STATUS_CREATED),
            joined: core::sync::atomic::AtomicBool::new(false),
            group: core::ptr::null_mut(),
            attributes: ThreadAttributes {
                name: core::ptr::null_mut(),
                variables: core::ptr::null_mut(),
                file: core::ptr::null(),
                line: 0,
                priority: 0,
                abort_on_exception: false,
                report_on_exception: true,
            },
            start_of_stack: core::ptr::null_mut(),
            end_of_stack: core::ptr::null_mut(),
            platform,
            suspend_status: core::sync::atomic::AtomicU32::new(SUSPEND_LAUNCHING),
            sleeping: false,
            mutexes: crate::array_storage::ArrayStorage::empty(),
            fiber_scheduler: Value::NIL,
            interrupts: ThreadInterrupts {
                pending: empty(),
                masks: empty(),
                delivering: Value::from_bits(0),
                lock: nat_thread_platform_interrupt_mutex(platform),
                sleep_lock: nat_thread_platform_sleep_mutex(platform),
                sleep_cond: nat_thread_platform_sleep_cond(platform),
                wakeup: false,
            },
        });
    }
    Ok(Value::from_bits(cell as u64))
}

/// Thread.allocate.
///
/// # Safety
///
/// `klass` is a live class and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_construct_thread(klass: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(create_thread(klass.to_bits() as *mut c_void, ne), payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_platform(thread: Value) -> *mut c_void {
    unsafe { (*thread_data(thread)).platform }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_suspend_status(thread: Value) -> *mut u32 {
    unsafe { (*thread_data(thread)).suspend_status.as_ptr() }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_thread_set_end_of_stack(thread: Value, end: *mut c_void) {
    unsafe { (*thread_data(thread)).end_of_stack = end };
}

/// The current thread's stack base, for checks that a pointer is on it.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_start_of_stack() -> *mut c_void {
    unsafe { (*thread_data(nat_rust_thread_current())).start_of_stack }
}

/// Marks what a Thread references, and for another live thread, its stack
/// and saved registers.
///
/// # Safety
///
/// `thread` is a live Thread and `visitor` comes from the collector.
pub(crate) unsafe fn trace_thread(thread: Value, visitor: *mut c_void, ne: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*thread_data(thread) };
    let mark = |value: Value| unsafe { crate::nat_rust_visit_value(visitor, value, ne, payload) };
    let mark_cell = |cell: *mut c_void| unsafe { crate::nat_rust_visit_cell(visitor, cell, ne, payload) };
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
    mark_storage(&data.args);
    mark_cell(data.block);
    mark(Value::from_bits(data.terminal_exception.fetch_add(0, core::sync::atomic::Ordering::SeqCst)));
    mark(data.interrupts.delivering);
    if data.has_value {
        mark(data.value);
    }
    mark_cell(data.attributes.name);
    mark_cell(data.attributes.variables);
    mark_storage(&data.mutexes);
    mark(data.fiber_scheduler);
    mark_cell(unsafe { core::ptr::addr_of!(KILL_CLASS).read() });
    mark_cell(data.group);
    mark_list(&data.interrupts.masks);
    mark_list(&data.interrupts.pending);
    mark_cell(data.current_fiber);
    mark_cell(data.main_fiber);
    // A dead thread's stack may already be gone; nothing it held matters.
    if read_atomic(&data.status) == STATUS_DEAD {
        return Status::Ok;
    }
    // The collecting thread scans its own stack as a root, and a launching
    // thread has nothing on its stack yet.
    if thread.to_bits() == unsafe { nat_rust_thread_current() }.to_bits() || read_atomic(&data.suspend_status) == SUSPEND_LAUNCHING {
        return Status::Ok;
    }
    let fake_stack = unsafe { crate::fiber_object::nat_rust_fiber_fake_stack(data.current_fiber) };
    unsafe { nat_gc_scan_memory(visitor, data.end_of_stack, data.start_of_stack, fake_stack) };
    let (mut start, mut end, mut exception) = (core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut());
    unsafe { nat_thread_platform_saved_state(data.platform, &mut start, &mut end, &mut exception) };
    // Unwinding can keep the exception outside the thread's stack.
    mark_cell(exception);
    unsafe { nat_gc_scan_memory(visitor, start, end, core::ptr::null_mut()) };
    Status::Ok
}

/// Whether the collector may free a Thread: only a dead one whose native
/// thread is gone or no longer joinable.
pub(crate) fn thread_collectible(thread: Value) -> bool {
    let data = unsafe { &*thread_data(thread) };
    read_atomic(&data.status) == STATUS_DEAD && (!data.thread_started || data.joined.fetch_or(false, core::sync::atomic::Ordering::SeqCst) || data.detached)
}

fn detach(thread: Value) {
    let data = unsafe { &mut *thread_data(thread) };
    if data.thread_started && !data.joined.fetch_or(false, core::sync::atomic::Ordering::SeqCst) && !data.detached {
        unsafe { pthread_detach(data.native_thread_handle) };
        data.detached = true;
    }
}

/// Releases a collected Thread's native resources.
///
/// # Safety
///
/// `thread` is a Thread being collected.
pub(crate) unsafe fn drop_thread(thread: Value) {
    detach(thread);
    let data = unsafe { &mut *thread_data(thread) };
    unsafe {
        free(data.interrupts.pending.data.cast());
        free(data.interrupts.masks.data.cast());
        crate::array_storage::nat_rust_array_storage_drop(&mut data.args);
        crate::array_storage::nat_rust_array_storage_drop(&mut data.mutexes);
        nat_thread_platform_destroy(data.platform);
    }
}

// Waits until a new thread can handle anything sent to it.
unsafe fn nat_rust_thread_wait_until_running(thread: Value) {
    let data = unsafe { &*thread_data(thread) };
    while read_atomic(&data.status) == STATUS_CREATED {
        unsafe { sched_yield() };
    }
}

/// Waits for the native thread to finish, once.
unsafe fn nat_rust_thread_join_native(thread: Value) {
    extern "C" {
        fn abort() -> !;
    }
    unsafe { nat_rust_thread_wait_until_running(thread) };
    let data = unsafe { &mut *thread_data(thread) };
    if data.joined.fetch_or(false, core::sync::atomic::Ordering::SeqCst) {
        return;
    }
    if data.thread_started && !data.detached {
        const EINVAL: c_int = 22;
        let error = unsafe { pthread_join(data.native_thread_handle, core::ptr::null_mut()) };
        if error != 0 && error != EINVAL {
            unsafe { crate::errors::write_stderr(b"[FATAL] unable to join thread\n") };
            unsafe { abort() };
        }
    }
    data.joined.fetch_or(true, core::sync::atomic::Ordering::SeqCst);
}

// The thread's main fiber runs on its own stack; create it on first use.
fn build_main_fiber(thread: Value) {
    let data = unsafe { &mut *thread_data(thread) };
    let pointer = thread.to_bits() as *mut c_void;
    if data.main_fiber.is_null() {
        let fiber = unsafe { crate::fiber_object::nat_rust_create_main_fiber(pointer, data.start_of_stack) };
        data.main_fiber = fiber;
        data.current_fiber = fiber;
    } else {
        unsafe { crate::fiber_object::nat_rust_attach_main_fiber(data.main_fiber, pointer, data.start_of_stack) };
    }
}

fn set_stack_bounds(thread: Value) {
    let data = unsafe { &mut *thread_data(thread) };
    unsafe { nat_thread_current_stack(&mut data.start_of_stack, &mut data.end_of_stack) };
}

// Binds the calling native thread to `thread`: the thread-locals, the native
// handles the collector suspends it with, its stack bounds, and its main
// fiber. Runs first on a new thread.
unsafe fn attach_native(thread: Value) {
    unsafe { nat_rust_set_thread_current(thread) };
    let data = unsafe { &mut *thread_data(thread) };
    unsafe { nat_thread_platform_attach(data.platform, nat_rust_thread_current_exception_slot()) };
    data.native_thread_handle = unsafe { pthread_self() };
    set_stack_bounds(thread);
    // Publish GC readiness only after both stack bounds are set.
    write_atomic(&data.suspend_status, SUSPEND_RUNNING);
    build_main_fiber(thread);
}

static mut PROCESS_ID: c_int = 0;

/// Creates the main thread and its fiber during startup.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_prepare_main_thread() {
    extern "C" {
        fn abort() -> !;
    }
    unsafe { core::ptr::addr_of_mut!(PROCESS_ID).write(getpid()) };
    let object = unsafe { (*crate::global_env::global_env_data()).classes[9] };
    let klass = unsafe { crate::constant::own_constant_value(object, c"Thread") };
    let mut native_exception = 0u64;
    let Ok(thread) = create_thread(klass, core::ptr::addr_of_mut!(native_exception).cast()) else {
        unsafe { crate::errors::write_stderr(b"[FATAL] could not create the main thread\n") };
        unsafe { abort() };
    };
    let data = unsafe { &mut *thread_data(thread) };
    write_atomic(&data.status, STATUS_ACTIVE);
    write_atomic(&data.suspend_status, SUSPEND_RUNNING);
    nat_rust_thread_set_main(thread.to_bits() as *mut c_void);
    unsafe { nat_rust_set_thread_current(thread) };
    build_main_fiber(thread);
}

/// Finishes the main thread once the runtime is up: its thread group, stack
/// bounds, registry entry, the wake pipe, and the signal handlers.
pub(crate) fn start_main_thread(env: *mut c_void, ne: *mut c_void) -> RubyResult<()> {
    let thread = unsafe { nat_rust_thread_main() };
    let mut payload = 0;
    crate::read_outcome(unsafe { nat_rust_thread_group_add_default(env, thread, ne, &mut payload) }, payload)?;
    set_stack_bounds(thread);
    build_main_fiber(thread);
    add_to_list(thread);
    crate::read_outcome(unsafe { nat_rust_setup_wake_pipe(env, ne, &mut payload) }, payload)?;
    unsafe { nat_install_signal_handlers() };
    Ok(())
}

/// Only the forking thread exists in a child process. The others are dead
/// there, and the collector must not wait for them to stop.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_thread_reset_after_fork() {
    let current = unsafe { nat_rust_thread_current() };
    let registry = unsafe { &mut *nat_rust_thread_registry() };
    let mut index = 0;
    while let Some(thread) = registry.get(index) {
        if thread.to_bits() != current.to_bits() {
            write_atomic(unsafe { &(*thread_data(thread)).status }, STATUS_DEAD);
        }
        index = index.wrapping_add(1);
    }
    registry.truncate(0);
    registry.push(current);
}

fn each_other_thread(mut callback: impl FnMut(Value)) {
    let registry = unsafe { &*nat_rust_thread_registry() };
    let main = nat_rust_thread_main_pointer() as u64;
    let mut index = 0;
    while let Some(thread) = registry.get(index) {
        if thread.to_bits() != main {
            callback(thread);
        }
        index = index.wrapping_add(1);
    }
}

fn all_threads(test: impl Fn(&ThreadData) -> bool, skip_main: bool) -> bool {
    let registry = unsafe { &*nat_rust_thread_registry() };
    let main = nat_rust_thread_main_pointer() as u64;
    let mut index = 0;
    while let Some(thread) = registry.get(index) {
        if !(skip_main && thread.to_bits() == main) && !test(unsafe { &*thread_data(thread) }) {
            return false;
        }
        index = index.wrapping_add(1);
    }
    true
}

/// Suspends every thread but the main one, saving their registers, so the
/// collector can scan them. The caller holds the GC lock.
pub(crate) fn stop_the_world() {
    while !all_threads(|data| read_atomic(&data.suspend_status) != SUSPEND_LAUNCHING, false) {
        unsafe { sched_yield() };
    }
    each_other_thread(|thread| {
        let data = unsafe { &*thread_data(thread) };
        unsafe { nat_thread_platform_suspend(data.platform, data.native_thread_handle, data.suspend_status.as_ptr()) };
    });
    while !all_threads(|data| read_atomic(&data.suspend_status) == SUSPEND_SUSPENDED, true) {
        unsafe { sched_yield() };
    }
}

/// Resumes the threads `stop_the_world` suspended.
pub(crate) fn wake_up_the_world() {
    each_other_thread(|thread| {
        let data = unsafe { &*thread_data(thread) };
        unsafe { nat_thread_platform_resume(data.platform, data.native_thread_handle, data.suspend_status.as_ptr()) };
    });
    while !all_threads(|data| read_atomic(&data.suspend_status) == SUSPEND_RUNNING, false) {
        unsafe { sched_yield() };
    }
}

static mut KILL_CLASS: *mut c_void = core::ptr::null_mut();

// The class of the exception Thread#kill unwinds a thread with: a hidden
// BasicObject subclass that ordinary `rescue` clauses can't catch.
fn thread_kill_class(ne: *mut c_void) -> RubyResult<*mut c_void> {
    let existing = unsafe { core::ptr::addr_of!(KILL_CLASS).read() };
    if !existing.is_null() {
        return Ok(existing);
    }
    let _lock = crate::gc::GcLock::new();
    let basic_object = Value::from_bits(unsafe { (*crate::global_env::global_env_data()).classes[1] } as u64);
    let metaclass = unsafe { crate::object::nat_rust_value_class(basic_object) };
    let class = crate::class_object::create_class(metaclass, ne)?;
    crate::class_object::initialize_named_subclass(class, basic_object, c"ThreadKillError", ne)?;
    unsafe { core::ptr::addr_of_mut!(KILL_CLASS).write(class.to_bits() as *mut c_void) };
    Ok(class.to_bits() as *mut c_void)
}

unsafe fn nat_rust_thread_kill_exception(_env: *mut c_void) -> Value {
    let mut native_exception = 0u64;
    let ne = core::ptr::addr_of_mut!(native_exception).cast();
    thread_kill_class(ne).and_then(|class| crate::exception_object::allocate_exception(class, Value::NIL, ne)).unwrap_or(Value::NIL)
}

unsafe fn nat_rust_thread_is_kill_exception(exception: Value) -> bool {
    let class = unsafe { core::ptr::addr_of!(KILL_CLASS).read() };
    !class.is_null() && unsafe { crate::object::nat_rust_value_class(exception) } == class
}

// Kills every other thread and waits for them to finish, at exit.
fn terminate_all(env: *mut c_void, ne: *mut c_void) {
    // A forked child keeps the parent's registry, but those native threads
    // don't exist here, so waiting for them would hang.
    if unsafe { getpid() } != unsafe { core::ptr::addr_of!(PROCESS_ID).read() } {
        return;
    }
    let Ok((observed, _observed_array)) = crate::array_object::ArrayHandle::create(0, ne) else { return };
    loop {
        let Ok((pending, _pending_array)) = crate::array_object::ArrayHandle::create(0, ne) else { return };
        {
            let _lock = crate::gc::GcLock::new();
            each_other_thread(|thread| {
                unsafe { pending.push_locked(thread) };
                let mut tracked = false;
                let mut index = 0;
                while let Some(value) = observed.get(index) {
                    tracked |= value.to_bits() == thread.to_bits();
                    index = index.wrapping_add(1);
                }
                if !tracked {
                    unsafe { observed.push_locked(thread) };
                }
            });
        }
        if pending.len() == 0 {
            break;
        }
        let mut index = 0;
        while let Some(thread) = pending.get(index) {
            let status = read_atomic(unsafe { &(*thread_data(thread)).status });
            if status != STATUS_DEAD && status != STATUS_ABORTING {
                let _ = crate::send_with_arguments(env, thread, c"kill", &[], ne);
            }
            index = index.wrapping_add(1);
        }
        unsafe { sched_yield() };
    }
    // Every Ruby body and cleanup handler has finished, so no worker can
    // race another's join or detach.
    let mut index = 0;
    while let Some(thread) = observed.get(index) {
        detach(thread);
        index = index.wrapping_add(1);
    }
}

/// Exits the process: at exit on the main thread, stops the other threads
/// and, when asked, frees the heap.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_clean_up_and_exit(status: c_int) -> ! {
    extern "C" {
        fn exit(status: c_int) -> !;
    }
    if unsafe { nat_rust_thread_current() }.to_bits() == nat_rust_thread_main_pointer() as u64 {
        let mut native_exception = 0u64;
        let env = unsafe { (*crate::global_env::global_env_data()).main_env };
        terminate_all(env, core::ptr::addr_of_mut!(native_exception).cast());
        if crate::gc::nat_rust_heap_release_at_exit() {
            crate::native_profiler::nat_rust_profiler_free();
        }
    }
    unsafe { exit(status) }
}
