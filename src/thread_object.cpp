#include <chrono>
#include <pthread.h>
#include <signal.h>
#include <type_traits>

#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

extern "C" bool nat_rust_thread_global_abort_on_exception() noexcept;
extern "C" bool nat_rust_thread_default_report_on_exception() noexcept;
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
            if (thread->abort_on_exception() || nat_rust_thread_global_abort_on_exception())
                Natalie::Value(Natalie::ThreadObject::main()).send(&e, Natalie::SymbolObject::intern("raise"), { exception });

            // Finally, we can exit the thread and run the cleanup handler.
            pthread_exit(exception);
        }
    }

    pthread_cleanup_pop(0);

    NAT_UNREACHABLE();
}

namespace Natalie {

extern "C" Rust::Status nat_rust_allocate_zeroed_object(uint64_t, int, size_t, std::exception_ptr *, uint64_t *) noexcept;

ThreadObject *ThreadObject::create(ClassObject *klass) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_allocate_zeroed_object(nat_llvm_pack(klass), static_cast<int>(Type::Thread), sizeof(Object) + sizeof(Data), &native_exception, &payload);
    auto *thread = static_cast<ThreadObject *>(nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).object());
    new (thread->data()) Data {};
    return thread;
}

ThreadObject *ThreadObject::create() {
    return create(GlobalEnv::the()->Object()->const_fetch("Thread"_s).as_class());
}

thread_local ThreadObject *tl_current_thread = nullptr;

ThreadObject *ThreadObject::current() {
    return tl_current_thread;
}

void ThreadObject::prepare_main_thread() {
    assert(!s_main); // can only be built once
    s_process_id = getpid();
    auto thread = ThreadObject::create();
    thread->data()->status = ThreadObject::Status::Active;
    thread->data()->suspend_status = ThreadObject::SuspendStatus::Running;
    thread->data()->current_fiber = thread->data()->main_fiber = FiberObject::create();
    tl_current_arg_stack = &thread->data()->current_fiber->data()->args_stack;
    s_main = thread;
    tl_current_thread = thread;
}

extern "C" Rust::Status nat_rust_thread_group_add_default(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

static void add_to_default_thread_group(Env *env, ThreadObject *thread) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_thread_group_add_default(env, nat_llvm_pack(thread), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" uint64_t nat_rust_thread_group_of(ThreadObject *thread) noexcept {
    auto *group = thread->group();
    return group ? nat_llvm_pack(group) : NIL_VALUE;
}

extern "C" void nat_rust_thread_set_group(ThreadObject *thread, Object *group) noexcept {
    thread->set_group(group);
}

void ThreadObject::finish_main_thread_setup(Env *env, void *start_of_stack) {
    assert(start_of_stack);
    auto thread = s_main;
    thread->data()->start_of_stack = start_of_stack;
    add_to_default_thread_group(env, thread);
    set_stack_for_thread(thread);
    thread->build_main_fiber();
    add_to_list(thread);
    setup_wake_pipe(env);
}

void ThreadObject::build_main_fiber() {
    if (!data()->main_fiber)
        data()->main_fiber = data()->current_fiber = FiberObject::create();
    tl_current_arg_stack = &data()->current_fiber->data()->args_stack;
    data()->main_fiber->data()->start_of_stack = data()->start_of_stack;
    data()->main_fiber->data()->thread = this;
#ifdef __SANITIZE_ADDRESS__
    data()->main_fiber->set_asan_fake_stack_start(__asan_get_current_fake_stack());
#endif
}

ThreadObject *ThreadObject::initialize(Env *env, Args &&args, Block *block) {
    if (this == ThreadObject::main())
        env->raise("ThreadError", "already initialized");

    if (data()->block)
        env->raise("ThreadError", "already initialized");

    if (!block)
        env->raise("ThreadError", "must be called with a block");

    add_to_default_thread_group(env, this);
    add_to_list(this);

    // DANGER ZONE ===========================================
    // Do not allocate any GC-managed object after this point
    // in this function. The ThreadObject::add_to_list() call
    // is protected by mutex, thus any thread added to the
    // list is guaranteed to be seen by the Garbage Collector
    // and the GC will wait until:
    //
    // 1. The thread is running (data()->suspend_status == SuspendStatus::Running)
    // 2. The thread is subsequently stopped by a SIGUSR1 signal.
    //
    // If you allocate GC-managed memory beyond this point,
    // you *will* lock the GC, and this thread (and thus the
    // whole program) will hang forever.

    auto saved_context = static_cast<SavedThreadContext *>(calloc(1, sizeof(SavedThreadContext)));
    data()->context = &saved_context->context;
#ifdef __APPLE__
    data()->context->uc_mcontext = &saved_context->machine_context;
    data()->context->uc_mcsize = sizeof(saved_context->machine_context);
#endif

    for (size_t i = 0; i < args.size(); i++)
        data()->args.push(args[i]);

    data()->block = block;

    // The dynamic caller link belongs to the parent thread's stack.
    block->clear_calling_env();

    data()->attributes.file = env->file();
    data()->attributes.line = env->line();

    data()->attributes.report_on_exception = nat_rust_thread_default_report_on_exception();

    NAT_THREAD_DEBUG("Creating thread %p", this);
    if (int error = pthread_create(&data()->native_thread_handle, nullptr, nat_create_thread, (void *)this)) {
        errno = error;
        env->raise_errno();
    }
    data()->thread_started = true;

    // END DANGER ZONE =======================================

    return this;
}

// Waits for the native thread to finish, once.
void ThreadObject::join_native() {
    wait_until_running();

    if (data()->joined)
        return;

    if (data()->thread_started && !data()->detached) {
        if (int error = pthread_join(data()->native_thread_handle, nullptr); error && error != EINVAL) {
            fprintf(stderr, "Unable to join thread: %s (%d)", strerror(error), error);
            abort();
        }
    }

    data()->joined = true;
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
// Throws a queued/terminal exception or returns Value::nil() if nothing was
// deliverable. Callers in throw paths can ignore the return value.
// Example code: https://en.cppreference.com/w/cpp/thread/thread/native_handle
extern "C" size_t nat_rust_thread_list_size() noexcept {
    return ThreadObject::list().size();
}

extern "C" uint64_t nat_rust_thread_list_at(size_t index) noexcept {
    return nat_llvm_pack(ThreadObject::list().at(index));
}

void ThreadObject::add_to_list(ThreadObject *thread) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    s_list.push(thread);
}

// Only the forking thread exists in a child process. The others are dead
// there, and the collector must not wait for them to stop.
extern "C" void nat_rust_thread_reset_after_fork() noexcept {
    auto *current = ThreadObject::current();
    TM::Vector<ThreadObject *> survivors;
    for (auto *thread : ThreadObject::list()) {
        if (thread == current)
            survivors.push(thread);
        else
            thread->set_status(ThreadObject::Status::Dead);
    }
    ThreadObject::list() = survivors;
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

static_assert(sizeof(pthread_mutex_t) <= 64, "update PTHREAD_MUTEX_SIZE in thread_object.rs");

extern "C" void nat_rust_mutex_unlock_without_checks(uint64_t) noexcept;

extern "C" void nat_rust_thread_add_mutex(ThreadObject *thread, Object *mutex) noexcept {
    thread->add_mutex(mutex);
}

extern "C" void nat_rust_thread_remove_mutex(ThreadObject *thread, Object *mutex) noexcept {
    thread->remove_mutex(mutex);
}

extern "C" FiberObject *nat_rust_fiber_current() noexcept {
    return FiberObject::current();
}

void ThreadObject::add_mutex(Object *mutex) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    for (auto existing : data()->mutexes) {
        if (existing.object() == mutex)
            return;
    }
    data()->mutexes.push(mutex);
}

void ThreadObject::remove_mutex(Object *mutex) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    for (size_t index = 0; index < data()->mutexes.size(); index++) {
        if (data()->mutexes[index].object() == mutex) {
            data()->mutexes.remove(index);
            return;
        }
    }
}

void ThreadObject::unlock_mutexes() const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    for (auto mutex : data()->mutexes)
        nat_rust_mutex_unlock_without_checks(nat_llvm_pack(mutex));
}

void ThreadObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    for (auto arg : data()->args)
        visitor.visit(arg);
    visitor.visit(data()->block);
    visitor.visit(data()->terminal_exception);
    if (data()->interrupts.delivering)
        visitor.visit(nat_llvm_unpack(data()->interrupts.delivering));
    if (data()->has_value)
        visitor.visit(data()->value);
    visitor.visit(data()->attributes.name);
    visitor.visit(data()->attributes.variables);
    for (auto mutex : data()->mutexes)
        visitor.visit(mutex);
    visitor.visit(data()->fiber_scheduler);
    visitor.visit(s_thread_kill_class);
    visitor.visit(data()->group);
    for (size_t i = 0; i < data()->interrupts.masks.length; i++)
        visitor.visit(nat_llvm_unpack(data()->interrupts.masks.data[i]));
    for (size_t i = 0; i < data()->interrupts.pending.length; i++)
        visitor.visit(nat_llvm_unpack(data()->interrupts.pending.data[i]));

    visitor.visit(data()->current_fiber);
    visitor.visit(data()->main_fiber);

    // If this thread is Dead, then it's possible the OS has already reclaimed
    // the stack space. We shouldn't have any remaining variables on the stack
    // that we need to keep anyway.
    if (data()->status == Status::Dead)
        return;

    visit_children_from_stack(visitor);
}

// If the thread status is Status::Created, it means its execution
// has not reached the try/catch handler yet. We shouldn't do
// anything to the thread that might cause it to terminate
// until its status is Status::Active.
void ThreadObject::wait_until_running() const {
    while (data()->status == Status::Created)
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
            if (thread->data()->status != Status::Dead && thread->data()->status != Status::Aborting)
                Value(thread).send(env, "kill"_s);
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
    assert(data()->mach_thread_port != MACH_PORT_NULL);
    int result;
    do {
        result = thread_suspend(data()->mach_thread_port);
    } while (result == KERN_ABORTED);
    assert(result == KERN_SUCCESS);

    // Unlike the signal handler on Linux, thread_suspend does not save any
    // registers for us. A live Ruby object may exist only in a register while
    // this worker is blocked in native code, so GC must scan this snapshot too.
#if defined(__arm64__)
    mach_msg_type_number_t count = ARM_THREAD_STATE64_COUNT;
    result = thread_get_state(data()->mach_thread_port, ARM_THREAD_STATE64,
        reinterpret_cast<thread_state_t>(&data()->context->uc_mcontext->__ss), &count);
    assert(result == KERN_SUCCESS);
    count = ARM_NEON_STATE64_COUNT;
    result = thread_get_state(data()->mach_thread_port, ARM_NEON_STATE64,
        reinterpret_cast<thread_state_t>(&data()->context->uc_mcontext->__ns), &count);
#else
    mach_msg_type_number_t count = x86_THREAD_STATE64_COUNT;
    result = thread_get_state(data()->mach_thread_port, x86_THREAD_STATE64,
        reinterpret_cast<thread_state_t>(&data()->context->uc_mcontext->__ss), &count);
    assert(result == KERN_SUCCESS);
    count = x86_FLOAT_STATE64_COUNT;
    result = thread_get_state(data()->mach_thread_port, x86_FLOAT_STATE64,
        reinterpret_cast<thread_state_t>(&data()->context->uc_mcontext->__fs), &count);
#endif
    assert(result == KERN_SUCCESS);
    data()->suspend_status = SuspendStatus::Suspended;
#else
    assert(data()->native_thread_handle);
    pthread_kill(data()->native_thread_handle, SIGUSR1);
    NAT_THREAD_DEBUG("sent suspend signal to thread %p", this);
#endif
}

void ThreadObject::resume() { // NOLINT "can be made const" warning only for Linux
#ifdef __APPLE__
    assert(data()->mach_thread_port != MACH_PORT_NULL);
    int result;
    do {
        result = thread_resume(data()->mach_thread_port);
    } while (result == KERN_ABORTED);
    assert(result == KERN_SUCCESS);
    data()->suspend_status = SuspendStatus::Running;
#else
    assert(data()->native_thread_handle);
    pthread_kill(data()->native_thread_handle, SIGUSR2);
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
    if (data()->suspend_status == SuspendStatus::Launching)
        return;

#ifdef __SANITIZE_ADDRESS__
    Heap::the().scan_memory(visitor, data()->end_of_stack, data()->start_of_stack, [&](Cell *potential_cell) {
        visit_children_from_asan_fake_stack(visitor, potential_cell);
    });
#else
    Heap::the().scan_memory(visitor, data()->end_of_stack, data()->start_of_stack);
#endif

    visit_children_from_context(visitor);
}

#ifdef __SANITIZE_ADDRESS__
NO_SANITIZE_ADDRESS void ThreadObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const {
    if (!data()->current_fiber)
        return;

    void *begin = nullptr;
    void *end = nullptr;
    void *real_stack = __asan_addr_is_in_fake_stack(data()->current_fiber->asan_fake_stack_start(), potential_cell, &begin, &end);

    if (!real_stack) return;

    Heap::the().scan_memory(visitor, begin, end);
}
#else
void ThreadObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const { }
#endif

NO_SANITIZE_ADDRESS void ThreadObject::visit_children_from_context(Visitor &visitor) const {
    auto saved_context = reinterpret_cast<SavedThreadContext *>(data()->context);
    // C++ unwinding can keep the exception in native heap storage, so it is
    // not sufficient to scan the worker's stack and registers alone.
    if (saved_context->current_exception)
        visitor.visit(*saved_context->current_exception);
    auto start = reinterpret_cast<std::byte *>(data()->context);
    Heap::the().scan_memory(visitor, start, start + sizeof(SavedThreadContext));
}
extern "C" ThreadAttributes *nat_rust_thread_attributes(ThreadObject *thread) noexcept {
    return thread->attributes();
}

// 0 = run, 1 = sleep, 2 = aborting, 3 = dead, 4 = dead by exception.
extern "C" uint8_t nat_rust_thread_status(ThreadObject *thread) noexcept {
    switch (thread->status_value()) {
    case ThreadObject::Status::Created:
        return 0;
    case ThreadObject::Status::Active:
        return thread->is_sleeping() ? 1 : 0;
    case ThreadObject::Status::Aborting:
        return thread->is_sleeping() ? 1 : 2;
    case ThreadObject::Status::Dead:
        return thread->terminal_exception() ? 4 : 3;
    }
    NAT_UNREACHABLE();
}

extern "C" HashObject *nat_rust_thread_storage(ThreadObject *thread, bool create) noexcept {
    auto fiber = thread->current_fiber();
    if (!fiber)
        return nullptr;
    return create ? fiber->ensure_thread_storage() : fiber->thread_storage();
}

extern "C" ThreadInterrupts *nat_rust_thread_interrupts(ThreadObject *thread) noexcept {
    return thread->interrupts();
}

extern "C" ThreadObject *nat_rust_thread_current() noexcept {
    return ThreadObject::current();
}

extern "C" bool nat_rust_thread_is_main(ThreadObject *thread) noexcept {
    return thread->is_main();
}

extern "C" void nat_rust_thread_wait_until_running(ThreadObject *thread) noexcept {
    thread->wait_until_running();
}

extern "C" void nat_rust_thread_set_aborting(ThreadObject *thread) noexcept {
    thread->set_status(ThreadObject::Status::Aborting);
}

extern "C" ExceptionObject *nat_rust_thread_kill_exception(Env *env) noexcept {
    return ExceptionObject::create(ThreadObject::thread_kill_class(env));
}

// ThreadKillError is a BasicObject subclass, so Ruby can't ask its class.
extern "C" bool nat_rust_thread_is_kill_exception(uint64_t exception) noexcept {
    auto klass = ThreadObject::thread_kill_class();
    return klass && nat_llvm_unpack(exception).klass() == klass;
}

extern "C" void nat_rust_thread_set_terminal_exception(ThreadObject *thread, uint64_t exception) noexcept {
    auto value = nat_llvm_unpack(exception);
    thread->set_terminal_exception(value.is_nil() ? nullptr : value.as_exception());
}

extern "C" void nat_rust_exception_set_cause(ExceptionObject *exception, ExceptionObject *cause) noexcept {
    exception->set_cause(cause);
}

extern "C" Rust::Status nat_rust_thread_deliver_pending(Env *, ThreadObject::CheckpointKind, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_thread_sleep(Env *, double, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

void ThreadObject::deliver_current_pending(Env *env, CheckpointKind kind) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_thread_deliver_pending(env, kind, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" ThreadObject *nat_rust_thread_main() noexcept {
    return ThreadObject::main();
}

extern "C" void nat_rust_thread_join_native(ThreadObject *thread) noexcept {
    thread->join_native();
}

extern "C" uint64_t nat_rust_thread_value(ThreadObject *thread) noexcept {
    return nat_llvm_pack(thread->value());
}

}
