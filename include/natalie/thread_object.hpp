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
#include <pthread.h>
#include <sys/types.h>
#include <sys/ucontext.h>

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

extern "C" ArrayStorage *nat_rust_thread_registry() noexcept;

class ThreadObject : public Object {
    friend struct ObjectLayout;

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

    // A thread's fields after the object header, in Rust's allocation.
    struct Data {
        ArrayStorage args { 0 };
        Block *block { nullptr };
        // The exception that killed this thread, if any. Written once at thread
        // exit (or to a ThreadKillError between Thread#kill and target wakeup).
        // Read by Thread#join / #value / #status. See thread_object.cpp comment
        // block above interrupt_timing_for_class.
        std::atomic<ExceptionObject *> terminal_exception { nullptr };
        pthread_t native_thread_handle {};
        bool thread_started { false };
        bool detached { false };
        Value value { Value::nil() };
        bool has_value { false };
        FiberObject *main_fiber { nullptr };
        FiberObject *current_fiber { nullptr };
        std::atomic<Status> status { Status::Created };
        std::atomic<bool> joined { false };
        Object *group { nullptr };
        ThreadAttributes attributes {};

        void *start_of_stack { nullptr };
        void *end_of_stack { nullptr };
        ucontext_t *context { nullptr };

        std::atomic<SuspendStatus> suspend_status { SuspendStatus::Launching };

        bool sleeping { false };

        ArrayStorage mutexes { 0 };

        Value fiber_scheduler { Value::nil() };

        // Platform-sized fields come last, after what Rust reads.
#ifdef __APPLE__
        thread_t mach_thread_port { MACH_PORT_NULL };
#endif

        pthread_mutex_t interrupt_mutex = PTHREAD_MUTEX_INITIALIZER;
        pthread_mutex_t sleep_mutex = PTHREAD_MUTEX_INITIALIZER;
        pthread_cond_t sleep_cond = PTHREAD_COND_INITIALIZER;
        ThreadInterrupts interrupts { {}, {}, 0, &interrupt_mutex, &sleep_mutex, &sleep_cond, false };
    };

    static ThreadObject *create();
    static ThreadObject *create(ClassObject *klass);

    ~ThreadObject() {
        free(data()->context);
        free(data()->interrupts.pending.data);
        free(data()->interrupts.masks.data);
        // In normal running, this destructor should only be called for threads that
        // are well and truly dead. See the is_collectible function.
        // But just in case the ThreadObject is destroyed while it's still running,
        // we don't want it throwing any exceptions.
        detach();
        data()->~Data();
    }

    static void prepare_main_thread();
    static void finish_main_thread_setup(Env *env, void *start_of_stack);

    ThreadObject *initialize(Env *env, Args &&args, Block *block);

    void set_native_thread_handle(pthread_t handle) { data()->native_thread_handle = handle; }

#ifdef __APPLE__
    void set_mach_thread_port(thread_t port) { data()->mach_thread_port = port; }
#endif

    Value to_s(Env *);

    void set_start_of_stack(void *ptr) { data()->start_of_stack = ptr; }
    void *start_of_stack() { return data()->start_of_stack; }

    void set_end_of_stack(void *ptr) { data()->end_of_stack = ptr; }
    void *end_of_stack() { return data()->end_of_stack; }

    void set_status(Status status) { data()->status = status; }
    Status status_value() const { return data()->status; }

    // The exception that terminated this thread (read by Thread#join /
    // #value / #status). The slot doubles as the "kill is pending" channel
    // between Thread#kill and the target's next checkpoint.
    void set_terminal_exception(ExceptionObject *exception) { data()->terminal_exception = exception; }
    ExceptionObject *terminal_exception() { return data()->terminal_exception; }

    ArrayObject *args() { return ArrayObject::create(data()->args.size(), data()->args.data()); }
    Block *block() { return data()->block; }

    bool is_alive() const {
        return data()->status == Status::Active || data()->status == Status::Created || data()->status == Status::Aborting;
    }

    bool is_main() const {
        return this == s_main;
    }

    void detach() {
        if (data()->thread_started && !data()->joined && !data()->detached) {
            pthread_detach(data()->native_thread_handle);
            data()->detached = true;
        }
    }

    void join_native();

    void set_value(Value value) {
        data()->value = value;
        data()->has_value = true;
    }
    Value value() const { return data()->has_value ? data()->value : Value::nil(); }

    ThreadAttributes *attributes() { return &data()->attributes; }

    void set_sleeping(bool sleeping) { data()->sleeping = sleeping; }
    bool is_sleeping() const { return data()->sleeping; }

    void build_main_fiber();
    FiberObject *main_fiber() { return data()->main_fiber; }
    FiberObject *current_fiber() { return data()->current_fiber; }

    bool is_collectible() {
        return data()->status == Status::Dead && (!data()->thread_started || data()->joined || data()->detached);
    }

    void add_mutex(Object *mutex);
    void remove_mutex(Object *mutex);

    void unlock_mutexes() const;

    Value fiber_scheduler() const { return data()->fiber_scheduler; }
    void set_fiber_scheduler(Value scheduler) {
        data()->fiber_scheduler = scheduler;
    }

    bool abort_on_exception() const { return data()->attributes.abort_on_exception; }
    bool report_on_exception() const { return data()->attributes.report_on_exception; }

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

    ThreadInterrupts *interrupts() { return &data()->interrupts; }
    void wait_until_running() const;

    ucontext_t *get_context() const { return data()->context; }

    void suspend();
    void resume();
    SuspendStatus suspend_status() const { return data()->suspend_status; }
    void set_suspend_status(SuspendStatus status) { data()->suspend_status = status; }

    Object *group() { return data()->group; }
    void set_group(Object *group) { data()->group = group; }

    void visit_children(Visitor &) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<ThreadObject {h} stack={h}..{h}>", this, data()->end_of_stack, data()->start_of_stack);
    }

    static ThreadObject *current();
    static ThreadObject *main() { return s_main; }

    static void add_to_list(ThreadObject *);
    static void remove_from_list(ThreadObject *);

    static bool i_am_main() { return tl_current_thread == s_main; }

    // The live threads, in a Rust-owned ArrayStorage.
    struct List {
        ArrayStorage *storage;

        struct Iterator {
            ArrayStorage *storage;
            size_t index;
            ThreadObject *operator*() const { return static_cast<ThreadObject *>((*storage)[index].object()); }
            Iterator &operator++() {
                ++index;
                return *this;
            }
            bool operator!=(const Iterator &other) const { return index != other.index; }
        };

        Iterator begin() const { return { storage, 0 }; }
        Iterator end() const { return { storage, storage->size() }; }
        size_t size() const { return storage->size(); }
    };

    static List list() { return { nat_rust_thread_registry() }; }

    static bool all_launched();
    static bool all_suspended_except_main();
    static bool all_running();

    static void set_current_sleeping(bool is_sleeping) { current()->set_sleeping(is_sleeping); }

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
    ThreadObject() = delete;
    Data *data() const { return reinterpret_cast<Data *>(reinterpret_cast<uintptr_t>(this) + sizeof(Object)); }

    ThreadObject(const ThreadObject &) = delete;

    void visit_children_from_stack(Visitor &) const;
    void visit_children_from_asan_fake_stack(Visitor &, Cell *) const;
    void visit_children_from_context(Visitor &) const;

    friend FiberObject;

    inline static ThreadObject *s_main = nullptr;
    inline static pid_t s_process_id { 0 };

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
