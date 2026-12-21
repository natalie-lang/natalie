// Thread::Queue and SizedQueue share a FIFO and separate lists of blocked
// readers and writers. The queue guard covers only native storage edits.
// Never run Ruby, acquire a sleep lock or park while holding it.
use super::{
    current_thread_value, deliver_pending, interrupt_handles, store_wakeup, thread_data, wait_for_thread, wakeup_requested, Checkpoint,
    Deadline, Locked,
};
use crate::array_object::ArrayObject;
use crate::env::EnvRef;
use crate::errors::{raise, Part};
use crate::integer_methods::integer_error;
use crate::object::{Gc, ObjectType, RObject, THREAD_QUEUE};
use crate::rust_method::rust_method;
use crate::{RubyResult, Value};
use alloc::collections::VecDeque;
use core::cell::UnsafeCell;
use core::ffi::{c_int, c_void};

extern "C" {
    fn nat_thread_fork_generation() -> u64;
}

#[derive(Default)]
struct State {
    items: VecDeque<Value>,
    readers: VecDeque<Value>,
    writers: VecDeque<Value>,
    generation: u64,
    limit: usize,
    closed: bool,
}

#[repr(C)]
struct Queue {
    base: RObject,
    access: crate::gc::StorageLock,
    state: UnsafeCell<State>,
}

unsafe impl ObjectType for Queue {
    const TYPE: c_int = THREAD_QUEUE;
}

pub(crate) fn construct(klass: Value) -> RubyResult<Value> {
    Gc::<Queue>::allocate_initialized(klass, |q| unsafe {
        core::ptr::addr_of_mut!((*q.as_ptr()).access).write(crate::gc::StorageLock::new());
        core::ptr::addr_of_mut!((*q.as_ptr()).state).write(UnsafeCell::new(State::default()));
    })
    .map(|q| q.value())
}

/// # Safety
/// The collector has stopped all mutators and supplied a live queue and visitor.
pub(crate) unsafe fn trace(object: *const c_void, visitor: *mut c_void) {
    let state = unsafe { &*(*object.cast::<Queue>()).state.get() };
    for list in [&state.items, &state.readers, &state.writers] {
        for value in list {
            unsafe { crate::nat_rust_visit_value(visitor, *value) };
        }
    }
}

/// # Safety
/// The collector is reclaiming this unreachable queue exactly once.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { core::ptr::drop_in_place((*object.cast::<Queue>()).state.get()) };
}

fn queue(value: Value) -> Gc<Queue> {
    Gc::from_value(value).unwrap_or_else(|| crate::abort())
}

impl Gc<Queue> {
    fn checked<R>(self, env: EnvRef, f: impl FnOnce(&mut State) -> R) -> RubyResult<R> {
        match self.edit(|s| (s.limit != 0).then(|| f(s))) {
            Some(result) => Ok(result),
            None => raise(env, c"TypeError", &[Part::Inspect(self.value()), Part::Text(b" not initialized")]),
        }
    }

    fn edit<R>(self, f: impl FnOnce(&mut State) -> R) -> R {
        let access = unsafe { &(*self.as_ptr()).access };
        let result = access.with_leaf(|| {
            let state = unsafe { &mut *(*self.as_ptr()).state.get() };
            let generation = unsafe { nat_thread_fork_generation() };
            if state.generation != generation {
                // A fork inherits queued values but none of the waiters.
                state.generation = generation;
                state.readers.clear();
                state.writers.clear();
            }
            f(state)
        });
        core::hint::black_box(self);
        result
    }
}

fn capacity(env: EnvRef, value: Value) -> RubyResult<usize> {
    match value.as_fixnum() {
        Some(n) if n > 0 => Ok(n as usize),
        _ => integer_error(env, c"RangeError", c"queue size too large"),
    }
}

crate::rust_call::rust_call!(nat_rust_queue_initialize, |env, receiver, args| {
    let limit = if args.get(1).is_nil() { usize::MAX } else { capacity(env, args.get(1))? };
    // The temporary buffer is not a GC root. Keep the collector out
    // until the items belong to the new queue.
    let _lock = crate::gc::GcLock::new();
    let mut items = VecDeque::new();
    if let Some(array) = Gc::<ArrayObject>::from_value(args.get(0)) {
        while let Some(item) = array.get(items.len()) {
            items.push_back(item);
        }
    }
    let initialized = queue(receiver).edit(|state| {
        if state.limit != 0 {
            return false;
        }
        state.items = items;
        state.limit = limit;
        true
    });
    if !initialized {
        return integer_error(env, c"TypeError", c"already initialized queue");
    }
    Ok(receiver)
});

// Publish the wakeup before releasing the queue. The waiter checks this
// flag under its sleep lock, covering a push between registration and sleep.
fn take_waiter(waiters: &mut VecDeque<Value>) -> Option<Value> {
    let thread = waiters.pop_front()?;
    store_wakeup(thread, true);
    Some(thread)
}

fn signal(thread: Option<Value>) {
    if let Some(thread) = thread {
        let handles = interrupt_handles(thread);
        let _lock = unsafe { Locked::new(handles.sleep_lock) };
        if wakeup_requested(thread) {
            unsafe { super::pthread_cond_signal(handles.sleep_cond) };
        }
        drop(_lock);
        core::hint::black_box(thread);
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Push(Value),
    Pop,
}

impl Operation {
    fn waiters(self, state: &mut State) -> &mut VecDeque<Value> {
        match self {
            Self::Push(_) => &mut state.writers,
            Self::Pop => &mut state.readers,
        }
    }
}

enum Step {
    Done(Value, Option<Value>),
    Closed,
    Empty,
    Full,
    CheckInterrupts(u64),
    Wait,
}

fn transfer(env: EnvRef, receiver: Value, op: Operation, nonblock: bool, timeout: Option<Value>) -> RubyResult<Value> {
    let deadline = if let Some(timeout) = timeout.filter(|t| !t.is_nil()) {
        if nonblock {
            return integer_error(env, c"ArgumentError", c"can't set a timeout if non_block is enabled");
        }
        if crate::object::is_string(timeout) || timeout.is_boolean() {
            return raise(
                env,
                c"TypeError",
                &[Part::Text(b"no implicit conversion of "), Part::Describe(timeout), Part::Text(b" into Float")],
            );
        }
        Some(Deadline::new(crate::numeric_double(env, timeout)?))
    } else {
        None
    };
    let q = queue(receiver);
    let thread = current_thread_value();
    let mut checked_generation = None;
    loop {
        let step = q.checked(env, |state| {
            // Check under the queue guard: a raise followed by a push must
            // be visible before we consume the item, even if we never sleep.
            let interrupts = &thread_data(thread).interrupts;
            if interrupts.pending.load(core::sync::atomic::Ordering::Acquire) {
                let generation = interrupts.native_interrupt_generation.load(core::sync::atomic::Ordering::Relaxed);
                if checked_generation != Some(generation) {
                    return Step::CheckInterrupts(generation);
                }
            }
            match op {
                Operation::Push(item) => {
                    if state.closed {
                        return Step::Closed;
                    }
                    if state.items.len() < state.limit {
                        state.items.push_back(item);
                        return Step::Done(receiver, take_waiter(&mut state.readers));
                    }
                    if nonblock {
                        return Step::Full;
                    }
                }
                Operation::Pop => {
                    if let Some(item) = state.items.pop_front() {
                        let writer = if state.items.len() < state.limit { take_waiter(&mut state.writers) } else { None };
                        return Step::Done(item, writer);
                    }
                    if nonblock {
                        return Step::Empty;
                    }
                    if state.closed {
                        return Step::Done(Value::NIL, None);
                    }
                }
            }
            store_wakeup(thread, false);
            op.waiters(state).push_back(thread);
            Step::Wait
        })?;
        match step {
            Step::Done(value, wake) => {
                signal(wake);
                return Ok(value);
            }
            Step::Closed => return integer_error(env, c"ClosedQueueError", c"queue closed"),
            Step::Empty => return integer_error(env, c"ThreadError", c"queue empty"),
            Step::Full => return integer_error(env, c"ThreadError", c"queue full"),
            Step::CheckInterrupts(generation) => {
                // Mask lookup can run Ruby. Release the guard first, and
                // don't retry the same masked interrupt indefinitely.
                if let Err(exit) = deliver_pending(env, thread, Checkpoint::NonBlocking) {
                    // Another waiter can use a notification we didn't consume.
                    signal(q.edit(|state| match op {
                        Operation::Pop if !state.items.is_empty() => take_waiter(&mut state.readers),
                        Operation::Push(_) if state.items.len() < state.limit => take_waiter(&mut state.writers),
                        _ => None,
                    }));
                    return Err(exit);
                }
                checked_generation = Some(generation);
                continue;
            }
            Step::Wait => {}
        };
        let remaining = deadline.as_ref().map(Deadline::remaining);
        let result = match remaining {
            Some(s) if s <= 0.0 || s.is_nan() => Ok(false),
            Some(s) if s.is_finite() => wait_for_thread(env, thread, s),
            _ => wait_for_thread(env, thread, -1.0),
        };
        let next = q.edit(|state| {
            let waiters = op.waiters(state);
            if let Some(i) = waiters.iter().position(|t| t.to_bits() == thread.to_bits()) {
                waiters.remove(i);
            } else if !matches!(result, Ok(true)) {
                // An interrupt or timeout beat a notification. Pass it on.
                return take_waiter(waiters);
            }
            None
        });
        signal(next);
        if !result? {
            return Ok(Value::NIL);
        }
    }
}

rust_method!(nat_rust_queue_push, |env, q, args, _, _| transfer(env, q, Operation::Push(args.get(0)), false, None));
rust_method!(nat_rust_sized_queue_push, |env, q, args, kw, _| transfer(
    env,
    q,
    Operation::Push(args.get(0)),
    args.get(1).is_truthy(),
    kw.get(0)
));
rust_method!(nat_rust_queue_pop, |env, q, args, kw, _| transfer(env, q, Operation::Pop, args.get(0).is_truthy(), kw.get(0)));
rust_method!(nat_rust_queue_closed, |_, q, _, _, _| Ok(Value::from_bool(queue(q).edit(|s| s.closed))));
rust_method!(nat_rust_queue_empty, |env, q, _, _, _| Ok(Value::from_bool(queue(q).checked(env, |s| s.items.is_empty())?)));
rust_method!(nat_rust_queue_length, |env, q, _, _, _| Ok(Value::from_nonnegative_fixnum(queue(q).checked(env, |s| s.items.len())?)));
rust_method!(nat_rust_queue_max, |env, q, _, _, _| Ok(Value::from_nonnegative_fixnum(queue(q).checked(env, |s| s.limit)?)));
rust_method!(nat_rust_queue_waiting, |_, q, _, _, _| Ok(Value::from_nonnegative_fixnum(
    queue(q).edit(|s| s.readers.len() + s.writers.len())
)));

fn wake_writers(q: Gc<Queue>, count: usize) {
    for _ in 0..count {
        let Some(thread) = q.edit(|s| take_waiter(&mut s.writers)) else { break };
        signal(Some(thread));
    }
}

rust_method!(nat_rust_queue_clear, |env, receiver, _, _, _| {
    let q = queue(receiver);
    let count = q.checked(env, |s| {
        s.items.clear();
        s.writers.len()
    })?;
    wake_writers(q, count);
    Ok(receiver)
});

rust_method!(nat_rust_queue_close, |_, receiver, _, _, _| {
    let q = queue(receiver);
    let count = q.edit(|s| {
        s.closed = true;
        s.writers.len()
    });
    wake_writers(q, count);
    while let Some(thread) = q.edit(|s| take_waiter(&mut s.readers)) {
        signal(Some(thread));
    }
    Ok(receiver)
});

crate::rust_call::rust_call!(nat_rust_queue_set_max, |env, receiver, args| {
    let limit = capacity(env, args.get(0))?;
    let q = queue(receiver);
    let count = q.checked(env, |s| {
        s.limit = limit;
        limit.saturating_sub(s.items.len()).min(s.writers.len())
    })?;
    wake_writers(q, count);
    Ok(args.get(0))
});
