#pragma once

#include "natalie/block.hpp"
#include "natalie/class_object.hpp"
#include "natalie/hash_object.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

#ifdef __APPLE__
#define _XOPEN_SOURCE
#include <mach/mach.h>
#endif
#include <atomic>
#include <condition_variable>
#include <sys/types.h>
#include <sys/ucontext.h>
#include <thread>

namespace Natalie {

extern thread_local ThreadObject *tl_current_thread;

// Keep in sync with ValueList and ThreadInterrupts in src/thread_object.rs.
struct ValueList {
    uint64_t *data { nullptr };
    size_t length { 0 };
    size_t capacity { 0 };
};

struct ThreadInterrupts {
    ValueList pending {};
    ValueList masks {};
    uint64_t delivering { 0 };
    pthread_mutex_t *lock { nullptr };
    pthread_mutex_t *sleep_lock { nullptr };
    pthread_cond_t *sleep_cond { nullptr };
    bool wakeup { false };
};

// Keep in sync with ThreadAttributes in src/thread_object.rs.
struct ThreadAttributes {
    StringObject *name { nullptr };
    HashObject *variables { nullptr };
    const char *file { nullptr };
    size_t line { 0 };
    int64_t priority { 0 };
    bool abort_on_exception { false };
    bool report_on_exception { true };
};

class ThreadObject : public Object {
public:
    enum class Status {
        // 'Created' is an internal state we use to track a thread
        // that is just starting up. We may need to wait a bit
        // before manipulating such a thread, thus you will see
        // wait_until_running() called in a few places.
        Created,

        // 'Active' means the thread is indeed running. Yay!
        Active,

        // 'Aborting' is set by Thread#kill. It means the thread
        // is about to die.
        Aborting,

        // 'Dead' means the thread is well and truly dead.
        // It could have exited naturally, or had an unhandled exception,
        // or it could have been killed.
        Dead,
    };

    enum class SuspendStatus {
        Launching,
        Running,
        Suspended,
    };

    static ThreadObject *create() {
        return new ThreadObject;
    }

    static ThreadObject *create(ClassObject *klass) {
        return new ThreadObject(klass);
    }

    static ThreadObject *create(ClassObject *klass, Block *block) {
        return new ThreadObject(klass, block);
    }

    virtual ~ThreadObject() {
        free(m_context);
        free(m_interrupts.pending.data);
        free(m_interrupts.masks.data);
        // In normal running, this destructor should only be called for threads that
        // are well and truly dead. See the is_collectible function.
        // But just in case the ThreadObject is destroyed while it's still running,
        // we don't want it throwing any exceptions.
        detach();
    }

    static void prepare_main_thread();
    static void finish_main_thread_setup(Env *env, void *start_of_stack);

    ThreadObject *initialize(Env *env, Args &&args, Block *block);

    std::thread::native_handle_type native_thread_handle() const { return m_native_thread_handle; }
    void set_native_thread_handle(std::thread::native_handle_type handle) { m_native_thread_handle = handle; }

#ifdef __APPLE__
    thread_t mach_thread_port() const { return m_mach_thread_port; }
    void set_mach_thread_port(thread_t port) { m_mach_thread_port = port; }
#endif

    Value to_s(Env *);

    void set_start_of_stack(void *ptr) { m_start_of_stack = ptr; }
    void *start_of_stack() { return m_start_of_stack; }

    void set_end_of_stack(void *ptr) { m_end_of_stack = ptr; }
    void *end_of_stack() { return m_end_of_stack; }

    void set_status(Status status) { m_status = status; }
    Status status_value() const { return m_status; }

    // The exception that terminated this thread (read by Thread#join /
    // #value / #status). The slot doubles as the "kill is pending" channel
    // between Thread#kill and the target's next checkpoint.
    void set_terminal_exception(ExceptionObject *exception) { m_terminal_exception = exception; }
    ExceptionObject *terminal_exception() { return m_terminal_exception; }

    ArrayObject *args() { return ArrayObject::create(m_args.size(), m_args.data()); }
    Block *block() { return m_block; }

    bool is_alive() const {
        return m_status == Status::Active || m_status == Status::Created || m_status == Status::Aborting;
    }

    bool is_main() const {
        return this == s_main;
    }

    bool is_current() const {
        return this == tl_current_thread;
    }

    void detach() {
        try {
            m_thread.detach();
        } catch (...) { }
    }

    Value join(Env *);

    Value sleep(Env *, float, Thread::MutexObject * = nullptr);

    void set_value(Value value) { m_value = value; }
    Value value(Env *);

    ThreadAttributes *attributes() { return &m_attributes; }

    void set_sleeping(bool sleeping) { m_sleeping = sleeping; }
    bool is_sleeping() const { return m_sleeping; }

    void build_main_fiber();
    FiberObject *main_fiber() { return m_main_fiber; }
    FiberObject *current_fiber() { return m_current_fiber; }

    virtual bool is_collectible() override {
        return m_status == Status::Dead && !m_thread.joinable();
    }

    void add_mutex(Thread::MutexObject *mutex);
    void remove_mutex(Thread::MutexObject *mutex);

    void unlock_mutexes() const;

    Value fiber_scheduler() const { return m_fiber_scheduler; }
    void set_fiber_scheduler(Value scheduler) {
        m_fiber_scheduler = scheduler;
    }

    bool abort_on_exception() const { return m_attributes.abort_on_exception; }
    bool report_on_exception() const { return m_attributes.report_on_exception; }

    enum class InterruptTiming {
        Immediate,
        OnBlocking,
        Never,
    };

    // Where in the thread's execution we're checking for pending exceptions.
    // Blocking checkpoints fire :immediate AND :on_blocking; NonBlocking
    // checkpoints (e.g. Thread.pass) fire only :immediate.
    enum class CheckpointKind {
        Blocking,
        NonBlocking,
    };

    ThreadInterrupts *interrupts() { return &m_interrupts; }
    void wait_until_running() const;

    ucontext_t *get_context() const { return m_context; }

    void suspend();
    void resume();
    SuspendStatus suspend_status() const { return m_suspend_status; }
    void set_suspend_status(SuspendStatus status) { m_suspend_status = status; }

    ThreadGroupObject *group() { return m_group; }
    void set_group(ThreadGroupObject *group) { m_group = group; }

    virtual void visit_children(Visitor &) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<ThreadObject {h} stack={h}..{h}>", this, m_end_of_stack, m_start_of_stack);
    }

    static ThreadObject *current();
    static ThreadObject *main() { return s_main; }

    static void add_to_list(ThreadObject *);
    static void remove_from_list(ThreadObject *);

    static Value stop(Env *);

    static bool i_am_main() { return tl_current_thread == s_main; }

    static TM::Vector<ThreadObject *> &list() { return s_list; }
    static Value list(Env *);

    static bool all_launched();
    static bool all_suspended_except_main();
    static bool all_running();

    static void set_current_sleeping(bool is_sleeping) { current()->set_sleeping(is_sleeping); }

    static bool default_report_on_exception() { return s_report_on_exception; }
    static bool set_default_report_on_exception(bool report) {
        s_report_on_exception = report;
        return report;
    }
    static bool set_default_report_on_exception(Value report) {
        s_report_on_exception = report.is_truthy();
        return s_report_on_exception;
    }

    static bool global_abort_on_exception() { return s_abort_on_exception; }
    static bool set_global_abort_on_exception(bool abrt) {
        s_abort_on_exception = abrt;
        return s_abort_on_exception;
    }
    static bool set_global_abort_on_exception(Value abrt) {
        s_abort_on_exception = abrt.is_truthy();
        return s_abort_on_exception;
    }

    // Throws the current thread's next deliverable interrupt, if any.
    static void deliver_current_pending(Env *env, CheckpointKind kind);

    static void setup_wake_pipe(Env *env);
    static int wake_pipe_read_fileno() { return s_wake_pipe_read_fileno; }
    static void wake_all();
    static void clear_wake_pipe();

    static ClassObject *thread_kill_class() { return s_thread_kill_class; }
    static ClassObject *thread_kill_class(Env *env) {
        if (!s_thread_kill_class)
            s_thread_kill_class = GlobalEnv::the()->BasicObject()->subclass(env, "ThreadKillError");
        return s_thread_kill_class;
    }

    static void terminate_all(Env *);

    static void stop_the_world_and_save_context();
    static void wake_up_the_world();

private:
    ThreadObject()
        : Object { Object::Type::Thread, GlobalEnv::the()->Object()->const_fetch("Thread"_s).as_class() } { }

    ThreadObject(ClassObject *klass)
        : Object { Object::Type::Thread, klass } { }

    ThreadObject(ClassObject *klass, Block *block)
        : Object { Object::Type::Thread, klass } { }

    ThreadObject(const ThreadObject &) = delete;

    void visit_children_from_stack(Visitor &) const;
    void visit_children_from_asan_fake_stack(Visitor &, Cell *) const;
    void visit_children_from_context(Visitor &) const;

    friend FiberObject;

    TM::Vector<Value> m_args;
    Block *m_block { nullptr };
    std::thread m_thread {};
    std::thread::native_handle_type m_native_thread_handle { 0 };
#ifdef __APPLE__
    thread_t m_mach_thread_port { MACH_PORT_NULL };
#endif
    // The exception that killed this thread, if any. Written once at thread
    // exit (or to a ThreadKillError between Thread#kill and target wakeup).
    // Read by Thread#join / #value / #status. See thread_object.cpp comment
    // block above interrupt_timing_for_class.
    std::atomic<ExceptionObject *> m_terminal_exception { nullptr };
    Optional<Value> m_value {};
    FiberObject *m_main_fiber { nullptr };
    FiberObject *m_current_fiber { nullptr };
    std::atomic<Status> m_status { Status::Created };
    std::atomic<bool> m_joined { false };
    ThreadGroupObject *m_group { nullptr };
    ThreadAttributes m_attributes {};

    void *m_start_of_stack { nullptr };
    void *m_end_of_stack { nullptr };
    ucontext_t *m_context { nullptr };

    std::atomic<SuspendStatus> m_suspend_status { SuspendStatus::Launching };

    bool m_sleeping { false };

    TM::Hashmap<Thread::MutexObject *> m_mutexes {};

    Value m_fiber_scheduler { Value::nil() };

    pthread_mutex_t m_interrupt_mutex = PTHREAD_MUTEX_INITIALIZER;
    pthread_mutex_t m_sleep_mutex = PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t m_sleep_cond = PTHREAD_COND_INITIALIZER;
    ThreadInterrupts m_interrupts { {}, {}, 0, &m_interrupt_mutex, &m_sleep_mutex, &m_sleep_cond, false };

    inline static ThreadObject *s_main = nullptr;
    inline static pid_t s_process_id { 0 };
    inline static TM::Vector<ThreadObject *> s_list {};
    inline static bool s_abort_on_exception { false };
    inline static bool s_report_on_exception { true };

    // In addition to the sleep condition which can wake a sleeping thread,
    // we also need a way to wake a thread that is blocked on reading
    // from a file descriptor. Any time select(2) is called, we can
    // add this s_wake_pipe_read_fileno to the fd_set so we have
    // a way to unblock the call. This is also signaled when any
    // IO object is closed, since we'll need to wake up any blocking
    // select() calls and check if the IO object was closed.
    // TODO: we'll need to rebuild these after a fork :-/
    inline static int s_wake_pipe_read_fileno { -1 };
    inline static int s_wake_pipe_write_fileno { -1 };

    // We use this special class as an off-the-books exception class
    // for killing threads. It cannot be rescued in user code, but it
    // does trigger `ensure` blocks.
    // We only build this class once it is needed.
    inline static ClassObject *s_thread_kill_class { nullptr };
};

}
