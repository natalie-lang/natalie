#include <chrono>
#include <pthread.h>
#include <signal.h>
#include <type_traits>

#include "natalie.hpp"
#include "natalie/thread/mutex_object.hpp"
#include "natalie/thread_object.hpp"

struct SavedThreadContext {
    ucontext_t context;
    Natalie::ExceptionObject **current_exception;
#ifdef __APPLE__
    std::remove_pointer_t<mcontext_t> machine_context;
#endif
};

static void set_stack_for_thread(Natalie::ThreadObject *thread_object) {
    auto thread_id = pthread_self();
#if defined(__APPLE__)
    auto start = pthread_get_stackaddr_np(thread_id);
    assert(start);
    auto stack_size = pthread_get_stacksize_np(thread_id);
    thread_object->set_start_of_stack(start);
    thread_object->set_end_of_stack((void *)((uintptr_t)start - stack_size + 8));
#else
    void *end;
    size_t stack_size;
    pthread_attr_t attr;
    pthread_getattr_np(thread_id, &attr);
    pthread_attr_getstack(&attr, &end, &stack_size);
    thread_object->set_start_of_stack((void *)((uintptr_t)end + stack_size));
    thread_object->set_end_of_stack(end);
    pthread_attr_destroy(&attr);
#endif
}

static void nat_thread_finish(void *thread_object) {
    auto thread = (Natalie::ThreadObject *)thread_object;

    std::lock_guard<std::recursive_mutex> lock(Natalie::g_gc_recursive_mutex);
    thread->unlock_mutexes();
    // The shutdown waiter must not observe an empty list while a worker
    // still accesses runtime mutexes during its final cleanup.
    thread->set_status(Natalie::ThreadObject::Status::Dead);
    Natalie::ThreadObject::remove_from_list(thread);
}

static void *nat_create_thread(void *thread_object) {
    NAT_THREAD_DEBUG("Thread launched %p", thread_object);

    auto thread = (Natalie::ThreadObject *)thread_object;
    Natalie::tl_current_thread = thread;
    reinterpret_cast<SavedThreadContext *>(thread->get_context())->current_exception = &Natalie::tl_current_exception;

    thread->set_native_thread_handle(pthread_self());
#ifdef __APPLE__
    thread->set_mach_thread_port(mach_thread_self());
#endif
    pthread_cleanup_push(nat_thread_finish, thread);
    set_stack_for_thread(thread);
    // Publish GC readiness only after both stack bounds are initialized.
    thread->set_suspend_status(Natalie::ThreadObject::SuspendStatus::Running);
    thread->build_main_fiber();
    Natalie::Env e {};

    // The thread is now "Active", which means enough of the setup code has
    // run that we should be able to handle anything the user code throws at us.
    thread->set_status(Natalie::ThreadObject::Status::Active);
    NAT_THREAD_DEBUG("Thread status set to Active %p", thread);

    auto args = thread->args();
    auto block = thread->block();

    try {
        // This is the guts of the thread --
        // the user code that does what we came here to do.
        auto return_value = block->run((&e), std::move(args), nullptr);

        // If Thread#kill was called but the thread completed before any
        // checkpoint fired the kill, drop it -- an undelivered kill is not
        // propagated to the joiner.
        if (auto term = thread->terminal_exception()) {
            if (term->klass() == Natalie::ThreadObject::thread_kill_class())
                thread->set_terminal_exception(nullptr);
        }

        // Store the value and exit the thread!
        // The cleanup handler does some additional housekeeping
        // as this thread is exiting.
        thread->set_value(return_value);
        pthread_exit(0);

    } catch (Natalie::ExceptionObject *exception) {
        // This code handles exceptions not rescued by user code.
        // This is where we report the error (if Thread#report_on_exception is true),
        // handle SystemExit et al, and where we abort the whole program
        // if Thread.abort_on_exception or Thread#abort_on_exception is true.

        if (exception->klass() == Natalie::ThreadObject::thread_kill_class()) {
            // This is the special ThreadKillError that user code
            // should not see. This means Thread#kill was called and this
            // exception has bubbled all the way up to this point.

            // But wait! If the thread had a pending (unrescued) exception
            // prior to the kill, we might need to print that out. Since
            // the thread is getting killed, such an exception cannot
            // abort the program. Saved by the bell!
            auto pending_exception = exception->cause();
            if (pending_exception) {
                // Thread#value and Thread#join need to raise this exception
                // in the joining thread, so park it in the terminal slot.
                thread->set_terminal_exception(pending_exception);

                // Now we can print it or handle SystemExit.
                Natalie::handle_top_level_exception(&e, pending_exception, false);
            } else {
                // ThreadKillError shouldn't be visible to user code, so make
                // sure it isn't what join/value sees.
                thread->set_terminal_exception(nullptr);
            }

            // OK, all good. Now we can exit the thread and let the
            // cleanup handler do its thing.
            pthread_exit(exception);

        } else {
            // Thread#value and Thread#join need to raise this exception in
            // the joining thread, so park it in the terminal slot.
            thread->set_terminal_exception(exception);

            // This is a regular Ruby Exception.
            // We need to potentially print it and/or handle SystemExit.
            Natalie::handle_top_level_exception(&e, exception, false);

            // The user might have said we should abort the whole program
            // if any thread fails, so this is where we do that.
            if (thread->abort_on_exception() || Natalie::ThreadObject::global_abort_on_exception())
                Natalie::ThreadObject::main()->raise(&e, { exception });

            // Finally, we can exit the thread and run the cleanup handler.
            pthread_exit(exception);
        }
    }

    pthread_cleanup_pop(0);

    NAT_UNREACHABLE();
}

namespace Natalie {

thread_local ThreadObject *tl_current_thread = nullptr;

// ===== Lock-ordering enforcement =====
//
// m_interrupt_lock and m_sleep_lock must never be held simultaneously by the
// same thread. sleep() holds sleep_lock and briefly nests interrupt_lock (via
// deliver_pending); raise() takes them in separate scopes. Any other ordering
// -- in particular, taking interrupt_lock then sleep_lock -- can deadlock
// against sleep().
//
// In debug builds we maintain a per-thread depth counter via the guard type
// below, and assert at every sleep_lock acquisition that the counter is zero.
// Release builds elide the depth tracking and the assertion, leaving
// InterruptLockGuard equivalent to std::lock_guard.
#ifndef NDEBUG
static thread_local int tl_interrupt_lock_depth = 0;
static void assert_no_interrupt_lock() { assert(tl_interrupt_lock_depth == 0); }
#else
static inline void assert_no_interrupt_lock() { }
#endif

struct InterruptLockGuard {
    std::lock_guard<std::mutex> guard;
    InterruptLockGuard(std::mutex &m)
        : guard(m) {
#ifndef NDEBUG
        tl_interrupt_lock_depth++;
#endif
    }
    ~InterruptLockGuard() {
#ifndef NDEBUG
        tl_interrupt_lock_depth--;
#endif
    }
};

static Value validate_key(Env *env, Value key) {
    if (key.is_string() || key.respond_to(env, "to_str"_s))
        key = key.to_str(env)->to_sym(env);
    if (!key.is_symbol())
        env->raise("TypeError", "{} is not a symbol", key.inspected(env));
    return key;
}

Value ThreadObject::pass(Env *env) {
    deliver_current_pending(env, CheckpointKind::NonBlocking);

    sched_yield();

    return Value::nil();
}

ThreadObject *ThreadObject::current() {
    return tl_current_thread;
}

Value ThreadObject::thread_kill(Env *env, Value thread) {
    if (!thread.is_thread())
        env->raise("TypeError", "wrong argument type {} (expected VM/thread)", thread.klass()->inspect_module());

    return thread.as_thread()->kill(env);
}

Value ThreadObject::stop(Env *env) {
    tl_current_thread->sleep(env, -1.0);
    return Value::nil();
}

bool ThreadObject::is_stopped() const {
    return m_sleeping || m_status == Status::Dead;
}

void ThreadObject::prepare_main_thread() {
    assert(!s_main); // can only be built once
    s_process_id = getpid();
    auto thread = ThreadObject::create();
    thread->m_status = ThreadObject::Status::Active;
    thread->m_suspend_status = ThreadObject::SuspendStatus::Running;
    thread->m_current_fiber = thread->m_main_fiber = FiberObject::create();
    tl_current_arg_stack = &thread->m_current_fiber->m_args_stack;
    s_main = thread;
    tl_current_thread = thread;
}

void ThreadObject::finish_main_thread_setup(Env *env, void *start_of_stack) {
    assert(start_of_stack);
    auto thread = s_main;
    thread->m_start_of_stack = start_of_stack;
    ThreadGroupObject::get_default()->add(env, thread);
    set_stack_for_thread(thread);
    thread->build_main_fiber();
    add_to_list(thread);
    setup_wake_pipe(env);
}

void ThreadObject::build_main_fiber() {
    if (!m_main_fiber)
        m_main_fiber = m_current_fiber = FiberObject::create();
    tl_current_arg_stack = &m_current_fiber->m_args_stack;
    m_main_fiber->m_start_of_stack = m_start_of_stack;
    m_main_fiber->m_thread = this;
#ifdef __SANITIZE_ADDRESS__
    m_main_fiber->set_asan_fake_stack_start(__asan_get_current_fake_stack());
#endif
}

ThreadObject *ThreadObject::initialize(Env *env, Args &&args, Block *block) {
    if (this == ThreadObject::main())
        env->raise("ThreadError", "already initialized");

    if (m_block)
        env->raise("ThreadError", "already initialized");

    if (!block)
        env->raise("ThreadError", "must be called with a block");

    add_to_list(this);
    ThreadGroupObject::get_default()->add(env, this);

    // DANGER ZONE ===========================================
    // Do not allocate any GC-managed object after this point
    // in this function. The ThreadObject::add_to_list() call
    // is protected by mutex, thus any thread added to the
    // list is guaranteed to be seen by the Garbage Collector
    // and the GC will wait until:
    //
    // 1. The thread is running (m_suspend_status == SuspendStatus::Running)
    // 2. The thread is subsequently stopped by a SIGUSR1 signal.
    //
    // If you allocate GC-managed memory beyond this point,
    // you *will* lock the GC, and this thread (and thus the
    // whole program) will hang forever.

    auto saved_context = static_cast<SavedThreadContext *>(calloc(1, sizeof(SavedThreadContext)));
    m_context = &saved_context->context;
#ifdef __APPLE__
    m_context->uc_mcontext = &saved_context->machine_context;
    m_context->uc_mcsize = sizeof(saved_context->machine_context);
#endif

    for (size_t i = 0; i < args.size(); i++)
        m_args.push(args[i]);

    m_block = block;

    // Clear the block's calling_env before the child thread starts, so
    // non_block_env() inside the thread does not walk into the env of the
    // parent and leak per-thread state like $~.
    block->clear_calling_env();

    m_file = env->file();
    m_line = env->line();

    m_report_on_exception = s_report_on_exception;

    NAT_THREAD_DEBUG("Creating thread %p", this);
    m_thread = std::thread { nat_create_thread, (void *)this };
    m_native_thread_handle = m_thread.native_handle();

    // END DANGER ZONE =======================================

    return this;
}

Value ThreadObject::to_s(Env *env) {
    String location;

    if (m_file && m_line)
        location = String::format(" {}:{}", *m_file, *m_line);

    auto formatted = String::format(
        "#<{}:{}{} {}>",
        m_klass->inspect_module(),
        String::hex(Object::object_id(this), String::HexFormat::LowercaseAndPrefixed),
        location,
        status());

    return StringObject::create(formatted, Encoding::ASCII_8BIT);
}

Value ThreadObject::status(Env *env) {
    auto status_string = status();
    if (m_status == Status::Dead) {
        if (m_terminal_exception)
            return Value::nil();
        return Value::False();
    }
    return StringObject::create(status_string);
}

String ThreadObject::status() {
    switch (m_status) {
    case Status::Created:
        return "run";
    case Status::Active:
        return m_sleeping ? "sleep" : "run";
    case Status::Aborting:
        return m_sleeping ? "sleep" : "aborting";
    case Status::Dead:
        return "dead";
    }
    NAT_UNREACHABLE();
}

Value ThreadObject::join(Env *env) {
    if (is_current())
        env->raise("ThreadError", "Target thread must not be current thread");

    if (is_main())
        env->raise("ThreadError", "Target thread must not be main thread");

    wait_until_running();

    if (m_joined)
        return this;

    try {
        m_thread.join();
    } catch (std::system_error &e) {
        if (e.code() == std::errc::invalid_argument) {
            // no biggie - thread was already joined
        } else {
            fprintf(stderr, "Unable to join thread: %s (%d)", e.what(), e.code().value());
            abort();
        }
    }

    m_joined = true;

    if (m_terminal_exception)
        env->raise_exception(m_terminal_exception);

    return this;
}

Value ThreadObject::kill(Env *env) {
    if (is_main()) {
        // FIXME: raise SystemExit
        exit(0);
    }

    if (m_status == Status::Dead)
        return this;

    wait_until_running();

    m_status = Status::Aborting;

    auto exception = ExceptionObject::create(thread_kill_class(env));

    // Chain the most recent pending exception (if any) as cause for
    // diagnostics, then clear the queue -- the thread is dying, so any queued
    // raises that hadn't fired yet are moot.
    {
        InterruptLockGuard lock(m_interrupt_lock);
        if (!m_pending_exceptions.is_empty()) {
            exception->set_cause(m_pending_exceptions.last());
            m_pending_exceptions.clear();
        } else if (m_delivering_exception) {
            exception->set_cause(m_delivering_exception);
        }
    }

    if (is_current()) {
        env->raise_exception(exception);
    } else {
        // Park in the terminal slot; deliver_pending() preempts anything else
        // when it sees a ThreadKillError there.
        m_terminal_exception = exception;
        wakeup(env);
        ThreadObject::wake_all();
    }

    return this;
}

// ===== Thread.handle_interrupt machinery =====
//
// Thread.handle_interrupt lets a thread say "if someone Thread#raises me right
// now, hold the exception until X". X is one of three timings:
//
//   :immediate    -- deliver right away (also the no-mask default).
//   :on_blocking  -- queue, deliver at the next blocking primitive
//                    (Mutex#sleep, Queue#pop, IO read, etc).
//   :never        -- queue, hold until the masking frame ends.
//
// State per thread (all under m_interrupt_lock):
//
//   m_interrupt_mask_stack  -- LIFO of frozen {Module/Class => Symbol} hashes.
//                              Innermost match wins; no match => :immediate.
//   m_pending_exceptions    -- FIFO of every async raise awaiting delivery,
//                              regardless of timing. Mask resolution is
//                              recomputed at drain time so mask changes
//                              between push and drain are honored.
//
// Separately, m_terminal_exception (atomic, no lock) holds:
//
//   - between Thread#kill and the target's next checkpoint, the ThreadKillError
//     that should preempt the queue
//   - after thread death, the unhandled exception that killed it (read by
//     Thread#join / #value / #status)
//
// The main flow:
//
//   Thread#raise (cross-thread or self-deferred)
//     -> push exception onto m_pending_exceptions under the lock
//     -> notify m_sleep_cond and wake_all() so a sleeping target hits its next
//        checkpoint promptly
//   Thread.current.raise with no mask (or :immediate match)
//     -> short-circuit: throw synchronously, no queue traversal
//
//   Checkpoints (current thread): deliver_pending(env, kind)
//     -> if a ThreadKillError is parked in m_terminal_exception, throw it
//        unconditionally (kill bypasses masks)
//     -> drain the first item in m_pending_exceptions whose mask resolution
//        is :immediate (always) or :on_blocking (only at Blocking)
//     -> throw it
//
//   Pass CheckpointKind::Blocking at real blocking primitives (sleep,
//   queue pop, IO read, mutex acquire, mask pop). Pass NonBlocking at
//   non-blocking yield points (Thread.pass) so yielding the scheduler
//   doesn't trip :on_blocking and collapse the timing distinction.
//
// Lock ordering invariant:
//   raise() takes m_interrupt_lock and m_sleep_lock in separate scopes -- it
//   never holds both at once. sleep() holds m_sleep_lock and briefly takes
//   m_interrupt_lock inside deliver_pending(); cond.wait() releases
//   m_sleep_lock before blocking, so this is safe.

static Optional<ThreadObject::InterruptTiming> interrupt_timing_from_symbol(SymbolObject *sym) {
    if (sym == "immediate"_s) return ThreadObject::InterruptTiming::Immediate;
    if (sym == "on_blocking"_s) return ThreadObject::InterruptTiming::OnBlocking;
    if (sym == "never"_s) return ThreadObject::InterruptTiming::Never;
    return {};
}

// Walk the mask stack innermost-first; first matching entry wins. No match
// (including an empty stack) means :immediate -- the no-mask default.
// Caller must hold m_interrupt_lock; the stack may otherwise be mutated
// mid-walk.
//
// For each mask (innermost first), walk the exception class's ancestor
// chain and look up each ancestor as an exact key. The most-specific
// ancestor present in the mask wins -- not the first hash entry in
// insertion order. This matches the behavior of `rescue`: a more
// specific class always takes precedence over a less specific one
// when both are listed.
static ThreadObject::InterruptTiming interrupt_timing_for_class(Env *env, const TM::Vector<HashObject *> &stack, ClassObject *exception_class) {
    using Timing = ThreadObject::InterruptTiming;
    if (stack.is_empty()) return Timing::Immediate;

    auto ancestors = exception_class->ancestors(env);

    for (size_t i = stack.size(); i > 0; --i) {
        auto mask = stack[i - 1];
        for (auto ancestor : *ancestors) {
            auto val = mask->get(env, ancestor);
            if (!val) continue;
            // val is guaranteed to be a Symbol resolvable to a timing by
            // push_interrupt_mask's up-front validation; value_or is purely
            // defensive.
            return interrupt_timing_from_symbol(val.value().as_symbol()).value_or(Timing::Immediate);
        }
    }
    return Timing::Immediate;
}

Value ThreadObject::raise(Env *env, Args &&args) {
    if (m_status == Status::Dead)
        return Value::nil();

    auto exception = ExceptionObject::create_for_raise(env, std::move(args), nullptr);

    // Self-raise with an :immediate-resolving mask: throw at the call site.
    // Anything else (cross-thread, or self with :on_blocking/:never)
    // queues for delivery at the target's next checkpoint.
    if (is_current()) {
        bool synchronous = false;
        {
            InterruptLockGuard lock(m_interrupt_lock);
            auto timing = interrupt_timing_for_class(env, m_interrupt_mask_stack, exception->klass());
            if (timing == InterruptTiming::Immediate) {
                synchronous = true;
            } else {
                m_pending_exceptions.push(exception);
            }
        }
        if (synchronous)
            env->raise_exception(exception);
        return Value::nil();
    }

    // Cross-thread: queue + notify. The lock is dropped before we touch
    // m_sleep_lock -- never hold both at once (see lock-ordering note).
    {
        InterruptLockGuard lock(m_interrupt_lock);
        m_pending_exceptions.push(exception);
    }

    assert_no_interrupt_lock();
    {
        std::unique_lock sleep_lock { m_sleep_lock };
        m_sleep_cond.notify_one();
    }

    // For threads blocked on read/select/etc, an extra global poke is needed
    // (this also nudges every other thread, harmlessly).
    ThreadObject::wake_all();

    return Value::nil();
}

Value ThreadObject::push_interrupt_mask(Env *env, Value mask_val) {
    // Coerce via to_hash (raises TypeError if not coercible). Then validate
    // each entry's value is one of :immediate / :on_blocking / :never. Keys
    // are not validated -- non-Module keys never match an exception's
    // ancestor chain and are silently no-op, matching Ruby semantics.
    //
    // Validation runs before any state mutation: if we raised mid-mutation
    // a partial frame would be visible to a concurrent raise() and ensure
    // (in src/thread.rb) would pop a frame we never pushed.
    auto mask = mask_val.to_hash(env);

    for (auto &entry : *mask) {
        if (!entry.val().is_symbol() || !interrupt_timing_from_symbol(entry.val().as_symbol()))
            env->raise("ArgumentError", "unknown mask signature");
    }

    // Defensive copy + freeze: callers are free to mutate their original hash
    // afterward, but the mask we're using for raise() decisions is fixed.
    auto frozen_mask = HashObject::create(env, *mask);
    frozen_mask->freeze();

    {
        InterruptLockGuard lock(m_interrupt_lock);
        m_interrupt_mask_stack.push(frozen_mask);
    }
    return Value::nil();
}

Value ThreadObject::pop_interrupt_mask(Env *env) {
    {
        InterruptLockGuard lock(m_interrupt_lock);
        if (m_interrupt_mask_stack.is_empty()) return Value::nil();
        m_interrupt_mask_stack.pop();
    }

    // Popping a :never frame may have just made one or more queued exceptions
    // deliverable under the new outer mask -- deliver them now, including
    // possibly throwing out of this call (Ruby ensure semantics).
    deliver_pending(env, CheckpointKind::Blocking);
    return Value::nil();
}

bool ThreadObject::has_pending_interrupt(Env *env, Optional<Value> error_class) {
    InterruptLockGuard lock(m_interrupt_lock);
    if (m_pending_exceptions.is_empty()) return false;
    if (!error_class) return true;
    auto klass_val = error_class.value();
    if (!klass_val.is_module())
        env->raise("TypeError", "class or module required");
    auto klass = klass_val.as_module();
    for (auto exc : m_pending_exceptions) {
        if (exc->klass()->ancestors_includes(env, klass))
            return true;
    }
    return false;
}

// Throws a queued/terminal exception or returns Value::nil() if nothing was
// deliverable. Callers in throw paths can ignore the return value.
Value ThreadObject::deliver_pending(Env *env, CheckpointKind kind) {
    // Kill bypasses the mask and the queue: if a ThreadKillError is parked
    // in the terminal slot (set by Thread#kill on a non-current target),
    // throw it before considering anything else. Atomic load is enough --
    // only Thread#kill writes here pre-mortem, and after the thread is Dead
    // it returns from raise()/kill() before touching this slot.
    if (auto term = m_terminal_exception.load()) {
        if (term->klass() == s_thread_kill_class) {
            m_terminal_exception = nullptr;
            env->raise_exception(term);
        }
    }

    // Drain a single eligible item from the pending queue. Any leftover
    // items wait for the next checkpoint.
    ExceptionObject *to_throw = nullptr;
    ExceptionObject *previous_delivery = nullptr;
    {
        InterruptLockGuard lock(m_interrupt_lock);
        for (size_t i = 0; i < m_pending_exceptions.size(); ++i) {
            auto exc = m_pending_exceptions[i];
            auto timing = interrupt_timing_for_class(env, m_interrupt_mask_stack, exc->klass());
            bool deliverable = (timing == InterruptTiming::Immediate)
                || (kind == CheckpointKind::Blocking && timing == InterruptTiming::OnBlocking);
            if (!deliverable) continue;
            to_throw = exc;
            previous_delivery = m_delivering_exception;
            m_delivering_exception = exc;
            m_pending_exceptions.remove(i);
            break;
        }
    }
    if (!to_throw) return Value::nil();

    // Normalizing an exception can run Ruby and hit another checkpoint. Keep
    // it visible to Thread#kill after it has left the pending queue.
    Defer delivered([this, previous_delivery] {
        InterruptLockGuard lock(m_interrupt_lock);
        m_delivering_exception = previous_delivery;
    });

    // .exception() may run user Ruby; must happen outside the lock. Skip it
    // for ThreadKillError because it is an internal sentinel that user code
    // never sees and shouldn't get a chance to override via #exception.
    if (to_throw->klass() != s_thread_kill_class)
        to_throw = Value(to_throw).send(env, "exception"_s, {}).as_exception_or_raise(env);
    env->raise_exception(to_throw);
}

Value ThreadObject::run(Env *env) {
    wakeup(env);
    return Value::nil();
}

Value ThreadObject::wakeup(Env *env) {
    if (m_status == Status::Dead)
        env->raise("ThreadError", "killed thread");

    wait_until_running();

    assert_no_interrupt_lock();
    {
        std::unique_lock sleep_lock { m_sleep_lock };
        m_wakeup = true;
        m_sleep_cond.notify_one();
    }

    return this;
}

Value ThreadObject::sleep(Env *env, float timeout, Thread::MutexObject *mutex_to_unlock) {
    timespec t_begin;
    if (::clock_gettime(CLOCK_MONOTONIC, &t_begin) < 0)
        env->raise_errno();

    auto calculate_elapsed = [&t_begin, &env] {
        timespec t_end;
        if (::clock_gettime(CLOCK_MONOTONIC, &t_end) < 0)
            env->raise_errno();
        int elapsed = t_end.tv_sec - t_begin.tv_sec;
        if (t_end.tv_nsec < t_begin.tv_nsec) elapsed--;
        return Value::integer(elapsed);
    };

    m_wakeup = false;
    if (mutex_to_unlock)
        mutex_to_unlock->unlock(env);

    if (timeout < 0.0) {
        assert_no_interrupt_lock();
        {
            std::unique_lock sleep_lock { m_sleep_lock };

            // The pre-wait drain MUST happen while holding sleep_lock,
            // otherwise a concurrent raise() could push to the deferred queue
            // and notify before we enter cond.wait, and the notification would
            // land with no waiter and be lost.
            //
            // This briefly nests m_interrupt_lock inside m_sleep_lock; that's
            // safe only because raise() never takes the two together (see
            // lock-ordering note above ::raise).
            deliver_pending(env, CheckpointKind::Blocking);

            if (!m_wakeup) {
                Defer done_sleeping([] { ThreadObject::set_current_sleeping(false); });
                ThreadObject::set_current_sleeping(true);

                m_sleep_cond.wait(sleep_lock);
            }
            m_wakeup = false;
        }

        // Post-wake drain after sleep_lock is released so deliver_pending
        // can throw (and unwind through the user's frames) freely.
        deliver_pending(env, CheckpointKind::Blocking);

        return calculate_elapsed();
    }

    const auto wait = std::chrono::nanoseconds(static_cast<int64_t>(timeout * 1000 * 1000 * 1000));
    assert_no_interrupt_lock();
    {
        std::unique_lock sleep_lock { m_sleep_lock };

        deliver_pending(env, CheckpointKind::Blocking);

        if (!m_wakeup) {
            Defer done_sleeping([] { ThreadObject::set_current_sleeping(false); });
            ThreadObject::set_current_sleeping(true);

            m_sleep_cond.wait_for(sleep_lock, wait);
        }
        m_wakeup = false;
    }

    deliver_pending(env, CheckpointKind::Blocking);

    return calculate_elapsed();
}

Value ThreadObject::value(Env *env) {
    join(env);
    return m_value.value_or(Value::nil());
}

Value ThreadObject::name(Env *env) {
    if (!m_name)
        return Value::nil();
    return StringObject::create(*m_name);
}

Value ThreadObject::set_name(Env *env, Value name) {
    if (name.is_nil()) {
        m_name.clear();
        return Value::nil();
    }

    auto name_str = name.to_str(env);
    if (strlen(name_str->c_str()) != name_str->bytesize())
        env->raise("ArgumentError", "string contains null byte");
    m_name = name_str->string();
    return name;
}

Value ThreadObject::priority(Env *env) const {
    return Value::integer(m_priority);
}

// Example code: https://en.cppreference.com/w/cpp/thread/thread/native_handle
Value ThreadObject::set_priority(Env *env, Value priority) {
    auto priority_int = priority.to_int(env);
    if (priority_int.is_bignum())
        env->raise("RangeError", "bignum too big to convert into 'long'");

    m_priority = priority_int.to_nat_int_t();
    if (m_priority > 3) m_priority = 3;
    if (m_priority < -3) m_priority = -3;

    sched_param sch;
    int policy;
    pthread_getschedparam(pthread_self(), &policy, &sch);
    sch.sched_priority = m_priority;
    // Ignore errors
    pthread_setschedparam(pthread_self(), SCHED_RR, &sch);

    return priority;
}

Value ThreadObject::fetch(Env *env, Value key, Optional<Value> default_value, Block *block) {
    key = validate_key(env, key);
    HashObject *hash = nullptr;
    if (m_current_fiber)
        hash = m_current_fiber->thread_storage();
    if (!hash)
        hash = HashObject::create();
    return hash->fetch(env, key, default_value, block);
}

bool ThreadObject::has_key(Env *env, Value key) {
    key = validate_key(env, key);
    HashObject *hash = nullptr;
    if (m_current_fiber)
        hash = m_current_fiber->thread_storage();
    if (!hash)
        return false;
    return hash->has_key(env, key);
}

Value ThreadObject::keys(Env *env) {
    HashObject *hash = nullptr;
    if (m_current_fiber)
        hash = m_current_fiber->thread_storage();
    if (!hash)
        return ArrayObject::create();
    return hash->keys(env);
}

Value ThreadObject::ref(Env *env, Value key) {
    key = validate_key(env, key);
    HashObject *hash = nullptr;
    if (m_current_fiber)
        hash = m_current_fiber->thread_storage();
    if (!hash)
        return Value::nil();
    return hash->ref(env, key);
}

Value ThreadObject::refeq(Env *env, Value key, Value value) {
    if (is_frozen())
        env->raise("FrozenError", "can't modify frozen thread locals");
    key = validate_key(env, key);
    assert(m_current_fiber);
    auto hash = m_current_fiber->ensure_thread_storage();
    hash->refeq(env, key, value);
    return value;
}

bool ThreadObject::has_thread_variable(Env *env, Value key) const {
    key = validate_key(env, key);
    return m_thread_variables && m_thread_variables->has_key(env, key);
}

Value ThreadObject::thread_variable_get(Env *env, Value key) {
    key = validate_key(env, key);
    if (!m_thread_variables)
        return Value::nil();
    return m_thread_variables->ref(env, key);
}

Value ThreadObject::thread_variable_set(Env *env, Value key, Value value) {
    if (is_frozen())
        env->raise("FrozenError", "can't modify frozen thread locals");
    key = validate_key(env, key);
    if (!m_thread_variables)
        m_thread_variables = HashObject::create();
    if (value.is_nil()) {
        m_thread_variables->delete_key(env, key, nullptr);
        return value;
    }
    return m_thread_variables->refeq(env, key, value);
}

Value ThreadObject::thread_variables(Env *env) const {
    if (!m_thread_variables)
        return ArrayObject::create();
    return m_thread_variables->keys(env);
}

Value ThreadObject::list(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto ary = ArrayObject::create(s_list.size());
    for (auto thread : s_list) {
        if (thread->m_status != ThreadObject::Status::Dead)
            ary->push(thread);
    }
    return ary;
}

void ThreadObject::add_to_list(ThreadObject *thread) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    s_list.push(thread);
}

void ThreadObject::remove_from_list(ThreadObject *thread) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    size_t i;
    bool found = false;
    for (i = 0; i < s_list.size(); ++i) {
        if (s_list.at(i) == thread) {
            found = true;
            break;
        }
    }
    assert(found);
    s_list.remove(i);
}

void ThreadObject::add_mutex(Thread::MutexObject *mutex) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    m_mutexes.set(mutex);
}

void ThreadObject::remove_mutex(Thread::MutexObject *mutex) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    m_mutexes.remove(mutex);
}

void ThreadObject::unlock_mutexes() const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    for (auto pair : m_mutexes)
        pair.first->unlock_without_checks();
}

void ThreadObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    for (auto arg : m_args)
        visitor.visit(arg);
    visitor.visit(m_block);
    visitor.visit(m_terminal_exception);
    visitor.visit(m_delivering_exception);
    if (m_value)
        visitor.visit(m_value.value());
    visitor.visit(m_thread_variables);
    for (auto pair : m_mutexes)
        visitor.visit(pair.first);
    visitor.visit(m_fiber_scheduler);
    visitor.visit(s_thread_kill_class);
    visitor.visit(m_group);
    for (auto mask : m_interrupt_mask_stack)
        visitor.visit(mask);
    for (auto exc : m_pending_exceptions)
        visitor.visit(exc);

    visitor.visit(m_current_fiber);
    visitor.visit(m_main_fiber);

    // If this thread is Dead, then it's possible the OS has already reclaimed
    // the stack space. We shouldn't have any remaining variables on the stack
    // that we need to keep anyway.
    if (m_status == Status::Dead)
        return;

    visit_children_from_stack(visitor);
}

// If the thread status is Status::Created, it means its execution
// has not reached the try/catch handler yet. We shouldn't do
// anything to the thread that might cause it to terminate
// until its status is Status::Active.
void ThreadObject::wait_until_running() const {
    while (m_status == Status::Created)
        sched_yield();
}

void ThreadObject::setup_wake_pipe(Env *env) {
    int pipefd[2];
    if (pipe2(pipefd, O_CLOEXEC | O_NONBLOCK) < 0)
        env->raise_errno();
    s_wake_pipe_read_fileno = pipefd[0];
    s_wake_pipe_write_fileno = pipefd[1];
}

void ThreadObject::wake_all() {
    assert(::write(s_wake_pipe_write_fileno, "!", 1) != -1);
}

void ThreadObject::clear_wake_pipe() {
    // arbitrarily-chosen buffer size just to avoid several single-byte reads
    constexpr int BUF_SIZE = 8;
    char buf[BUF_SIZE];
    ssize_t bytes;
    do {
        // This fd is non-blocking, so this can set errno to EAGAIN,
        // but we don't care -- we just want the buffer to be empty.
        bytes = ::read(s_wake_pipe_read_fileno, buf, BUF_SIZE);
    } while (bytes > 0);
}

bool ThreadObject::all_launched() {
    for (auto thread : ThreadObject::list()) {
        if (thread->suspend_status() == SuspendStatus::Launching)
            return false;
    }
    return true;
}

bool ThreadObject::all_suspended_except_main() {
    for (auto thread : ThreadObject::list()) {
        if (thread->is_main())
            continue;
        if (thread->suspend_status() != SuspendStatus::Suspended)
            return false;
    }
    return true;
}

bool ThreadObject::all_running() {
    for (auto thread : ThreadObject::list()) {
        if (thread->suspend_status() != SuspendStatus::Running)
            return false;
    }
    return true;
}

void ThreadObject::terminate_all(Env *env) {
    // fork currently preserves the parent's registry. Those native threads
    // do not exist in the child, so attempting to wait for them would hang.
    if (getpid() != s_process_id)
        return;
    Value observed = ArrayObject::create();
    NAT_GC_GUARD_VALUE(observed);
    for (;;) {
        Vector<ThreadObject *> pending;
        {
            std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
            for (auto thread : s_list) {
                if (thread->is_main())
                    continue;
                pending.push(thread);
                bool tracked = false;
                for (auto value : *observed.as_array()) {
                    if (value.as_thread() == thread) {
                        tracked = true;
                        break;
                    }
                }
                if (!tracked)
                    observed.as_array()->push(thread);
            }
        }
        if (pending.is_empty())
            break;
        for (auto thread : pending) {
            if (thread->m_status != Status::Dead && thread->m_status != Status::Aborting)
                thread->kill(env);
        }
        sched_yield();
    }
    // All Ruby bodies and cleanup handlers have finished, so no worker can
    // race C++ static destruction or another worker's join/detach operations.
    for (auto value : *observed.as_array())
        value.as_thread()->detach();
}

void ThreadObject::stop_the_world_and_save_context() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    assert(current()->is_main());

    NAT_THREAD_DEBUG("waiting till all threads have launched");
    while (!all_launched()) {
        sched_yield();
    }

    NAT_THREAD_DEBUG("sending signals to suspend all threads except main");
    for (auto thread : ThreadObject::list()) {
        if (thread->is_main())
            continue;
        thread->suspend();
    }

    NAT_THREAD_DEBUG("waiting for threads to suspend");
    while (!all_suspended_except_main()) {
        NAT_THREAD_DEBUG("spinning...");
        sched_yield();
    }

    NAT_THREAD_DEBUG("all threads indicated they have suspended");
}

void ThreadObject::wake_up_the_world() {
    NAT_THREAD_DEBUG("sending signals to resume all threads except main");
    for (auto thread : ThreadObject::list()) {
        if (thread->is_main())
            continue;
        thread->resume();
    }

    NAT_THREAD_DEBUG("waiting for threads to resume");
    while (!all_running()) {
        NAT_THREAD_DEBUG("spinning...");
        sched_yield();
    }

    NAT_THREAD_DEBUG("all threads indicated they have resumed");
}

void ThreadObject::suspend() { // NOLINT "can be made const" warning only for Linux
#ifdef __APPLE__
    assert(m_mach_thread_port != MACH_PORT_NULL);
    int result;
    do {
        result = thread_suspend(m_mach_thread_port);
    } while (result == KERN_ABORTED);
    assert(result == KERN_SUCCESS);

    // Unlike the signal handler on Linux, thread_suspend does not save any
    // registers for us. A live Ruby object may exist only in a register while
    // this worker is blocked in native code, so GC must scan this snapshot too.
#if defined(__arm64__)
    mach_msg_type_number_t count = ARM_THREAD_STATE64_COUNT;
    result = thread_get_state(m_mach_thread_port, ARM_THREAD_STATE64,
        reinterpret_cast<thread_state_t>(&m_context->uc_mcontext->__ss), &count);
    assert(result == KERN_SUCCESS);
    count = ARM_NEON_STATE64_COUNT;
    result = thread_get_state(m_mach_thread_port, ARM_NEON_STATE64,
        reinterpret_cast<thread_state_t>(&m_context->uc_mcontext->__ns), &count);
#else
    mach_msg_type_number_t count = x86_THREAD_STATE64_COUNT;
    result = thread_get_state(m_mach_thread_port, x86_THREAD_STATE64,
        reinterpret_cast<thread_state_t>(&m_context->uc_mcontext->__ss), &count);
    assert(result == KERN_SUCCESS);
    count = x86_FLOAT_STATE64_COUNT;
    result = thread_get_state(m_mach_thread_port, x86_FLOAT_STATE64,
        reinterpret_cast<thread_state_t>(&m_context->uc_mcontext->__fs), &count);
#endif
    assert(result == KERN_SUCCESS);
    m_suspend_status = SuspendStatus::Suspended;
#else
    assert(m_native_thread_handle);
    pthread_kill(m_native_thread_handle, SIGUSR1);
    NAT_THREAD_DEBUG("sent suspend signal to thread %p", this);
#endif
}

void ThreadObject::resume() { // NOLINT "can be made const" warning only for Linux
#ifdef __APPLE__
    assert(m_mach_thread_port != MACH_PORT_NULL);
    int result;
    do {
        result = thread_resume(m_mach_thread_port);
    } while (result == KERN_ABORTED);
    assert(result == KERN_SUCCESS);
    m_suspend_status = SuspendStatus::Running;
#else
    assert(m_native_thread_handle);
    pthread_kill(m_native_thread_handle, SIGUSR2);
    NAT_THREAD_DEBUG("sent resume signal to thread %p", this);
#endif
}

NO_SANITIZE_ADDRESS void ThreadObject::visit_children_from_stack(Visitor &visitor) const {
    // If this is the currently active thread,
    // we don't need walk its stack a second time.
    if (tl_current_thread == this)
        return;

    // If this thread is still in the state of being setup, the stack might not be
    // known yet. Plus, there shouldn't be any GC-managed variables on the stack yet.
    if (m_suspend_status == SuspendStatus::Launching)
        return;

#ifdef __SANITIZE_ADDRESS__
    Heap::the().scan_memory(visitor, m_end_of_stack, m_start_of_stack, [&](Cell *potential_cell) {
        visit_children_from_asan_fake_stack(visitor, potential_cell);
    });
#else
    Heap::the().scan_memory(visitor, m_end_of_stack, m_start_of_stack);
#endif

    visit_children_from_context(visitor);
}

#ifdef __SANITIZE_ADDRESS__
NO_SANITIZE_ADDRESS void ThreadObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const {
    if (!m_current_fiber)
        return;

    void *begin = nullptr;
    void *end = nullptr;
    void *real_stack = __asan_addr_is_in_fake_stack(m_current_fiber->asan_fake_stack_start(), potential_cell, &begin, &end);

    if (!real_stack) return;

    Heap::the().scan_memory(visitor, begin, end);
}
#else
void ThreadObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const { }
#endif

NO_SANITIZE_ADDRESS void ThreadObject::visit_children_from_context(Visitor &visitor) const {
    auto saved_context = reinterpret_cast<SavedThreadContext *>(m_context);
    // C++ unwinding can keep the exception in native heap storage, so it is
    // not sufficient to scan the worker's stack and registers alone.
    if (saved_context->current_exception)
        visitor.visit(*saved_context->current_exception);
    auto start = reinterpret_cast<std::byte *>(m_context);
    Heap::the().scan_memory(visitor, start, start + sizeof(SavedThreadContext));
}
}
