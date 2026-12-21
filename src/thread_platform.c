// The platform side of threads: stack bounds, the native handles and locks
// each Ruby Thread owns, and suspending a thread so the collector can scan
// its stack and registers (Mach thread calls on macOS, signals elsewhere).
#if !defined(__APPLE__)
#define _GNU_SOURCE
#endif

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef __APPLE__
#include <mach/mach.h>
#else
#include <sys/ucontext.h>
#endif

#ifndef __APPLE__
static int gc_suspend_signal;
static int gc_resume_signal;
#endif

enum {
    SUSPEND_LAUNCHING = 0,
    SUSPEND_RUNNING = 1,
    SUSPEND_SUSPENDED = 2,
};

// Only the single surviving thread in a forked child changes this.
static uint64_t fork_generation;

uint64_t nat_thread_fork_generation(void) {
    return fork_generation;
}

struct nat_thread_platform {
    uint64_t generation;
    // What the collector scans for a suspended thread: its saved registers.
    ucontext_t context;
#ifdef __APPLE__
    struct __darwin_mcontext64 machine_context;
#endif
    // The thread's exception slot (src/thread_locals.c), which unwinding
    // can keep alive outside its stack.
    void **current_exception;
#ifdef __APPLE__
    thread_t mach_port;
#endif
    pthread_mutex_t interrupt_mutex;
    pthread_mutex_t sleep_mutex;
    pthread_cond_t sleep_cond;
    pthread_mutex_t join_mutex;
    pthread_cond_t join_cond;
};

void *nat_rust_thread_current(void);
struct nat_thread_platform *nat_rust_thread_platform(void *thread);
uint32_t *nat_rust_thread_suspend_status(void *thread);
void nat_rust_thread_set_end_of_stack(void *thread, void *end);

int nat_thread_wake_pipe(int fds[2]) {
    int error;
    if (pipe(fds) == -1)
        return errno;

    // Never occupy a closed standard stream with a runtime descriptor.
    for (int end = 0; end < 2; end++) {
        if (fds[end] <= STDERR_FILENO) {
            int fd = fcntl(fds[end], F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
            if (fd == -1)
                goto failed;
            close(fds[end]);
            fds[end] = fd;
        } else if (fcntl(fds[end], F_SETFD, FD_CLOEXEC) == -1) {
            goto failed;
        }
        if (fcntl(fds[end], F_SETFL, O_NONBLOCK) == -1)
            goto failed;
    }
    return 0;

failed:
    error = errno;
    close(fds[0]);
    close(fds[1]);
    return error;
}

// Both sleep and join use elapsed time, including across wall clock changes.
static void init_condition(pthread_cond_t *condition) {
#ifdef __APPLE__
    pthread_cond_init(condition, NULL);
#else
    pthread_condattr_t attributes;
    pthread_condattr_init(&attributes);
    pthread_condattr_setclock(&attributes, CLOCK_MONOTONIC);
    pthread_cond_init(condition, &attributes);
    pthread_condattr_destroy(&attributes);
#endif
}

int nat_thread_wait_for(pthread_cond_t *condition, pthread_mutex_t *mutex, const struct timespec *duration) {
#ifdef __APPLE__
    return pthread_cond_timedwait_relative_np(condition, mutex, duration);
#else
    struct timespec deadline;
    clock_gettime(CLOCK_MONOTONIC, &deadline);
    deadline.tv_sec += duration->tv_sec;
    deadline.tv_nsec += duration->tv_nsec;
    if (deadline.tv_nsec >= 1000000000) {
        deadline.tv_sec++;
        deadline.tv_nsec -= 1000000000;
    }
    return pthread_cond_timedwait(condition, mutex, &deadline);
#endif
}

// Set once at process startup, before any worker can read these.
static size_t thread_stack_size;
static size_t fiber_stack_size = 1024 * 1024;

static size_t machine_stack_size(const char *name, size_t fallback) {
    const char *text = getenv(name);
    if (!text || *text < '0' || *text > '9')
        return fallback;

    char *end;
    errno = 0;
    unsigned long bytes = strtoul(text, &end, 10);
    long page = sysconf(_SC_PAGESIZE);
    if (errno || *end || page <= 0 || bytes > PTRDIFF_MAX - (size_t)page)
        return fallback;

    // Leave headroom for native frames even when given a tiny value.
    size_t minimum = 256 * 1024;
    if (bytes < minimum)
        bytes = minimum;
    return ((bytes + page - 1) / page) * page;
}

void nat_init_stack_sizes(void) {
    thread_stack_size = machine_stack_size("RUBY_THREAD_MACHINE_STACK_SIZE", 0);
    fiber_stack_size = machine_stack_size("RUBY_FIBER_MACHINE_STACK_SIZE", fiber_stack_size);
}

size_t nat_fiber_stack_size(void) {
    return fiber_stack_size;
}

// A priority hint must never switch the thread to a real-time policy.
// Linux's normal scheduler has only one priority, so the Ruby value alone applies.
int nat_thread_adjust_priority(pthread_t target, int delta) {
    int low = sched_get_priority_min(SCHED_OTHER);
    int high = sched_get_priority_max(SCHED_OTHER);
    if (low < 0 || high <= low)
        return ENOTSUP;
    int policy;
    struct sched_param param;
    if (pthread_getschedparam(target, &policy, &param) || policy != SCHED_OTHER)
        return ENOTSUP;
    int64_t priority = (int64_t)param.sched_priority + delta;
    if (priority < low || priority > high)
        return EINVAL;
    param.sched_priority = (int)priority;
    return pthread_setschedparam(target, policy, &param);
}

// Ruby joins wait for the runtime's completion notification. The native
// thread can release its stack as soon as it exits, even if nobody joins.
int nat_thread_create(void *(*entry)(void *), void *argument) {
    pthread_attr_t attributes;
    int error = pthread_attr_init(&attributes);
    if (error)
        return error;
    error = pthread_attr_setdetachstate(&attributes, PTHREAD_CREATE_DETACHED);
    if (!error && thread_stack_size)
        error = pthread_attr_setstacksize(&attributes, thread_stack_size);
    if (!error) {
        pthread_t handle;
        error = pthread_create(&handle, &attributes, entry, argument);
    }
    pthread_attr_destroy(&attributes);
    return error;
}

struct nat_thread_platform *nat_thread_platform_create(void) {
    struct nat_thread_platform *platform = calloc(1, sizeof(struct nat_thread_platform));
    if (!platform)
        return NULL;
    platform->generation = fork_generation;
#ifdef __APPLE__
    platform->context.uc_mcontext = &platform->machine_context;
    platform->context.uc_mcsize = sizeof(platform->machine_context);
#endif
    pthread_mutex_init(&platform->interrupt_mutex, NULL);
    pthread_mutex_init(&platform->sleep_mutex, NULL);
    init_condition(&platform->sleep_cond);
    pthread_mutex_init(&platform->join_mutex, NULL);
    init_condition(&platform->join_cond);
    return platform;
}

void nat_thread_platform_after_fork(struct nat_thread_platform *current) {
    fork_generation++;
    // The surviving thread may itself have had joiners in the parent.
    current->join_mutex = (pthread_mutex_t)PTHREAD_MUTEX_INITIALIZER;
    init_condition(&current->join_cond);
}

static int nat_thread_platform_inherited(struct nat_thread_platform *platform) {
    return platform->generation != fork_generation;
}

void nat_thread_platform_destroy(struct nat_thread_platform *platform) {
    // Destroying a copied condition variable can wait forever for waiters
    // that exist only in the parent, including on already exited targets.
    if (!nat_thread_platform_inherited(platform)) {
        pthread_cond_destroy(&platform->join_cond);
        pthread_mutex_destroy(&platform->join_mutex);
        pthread_mutex_destroy(&platform->interrupt_mutex);
        pthread_mutex_destroy(&platform->sleep_mutex);
        pthread_cond_destroy(&platform->sleep_cond);
    }
    free(platform);
}

pthread_mutex_t *nat_thread_platform_interrupt_mutex(struct nat_thread_platform *platform) {
    return &platform->interrupt_mutex;
}

pthread_mutex_t *nat_thread_platform_sleep_mutex(struct nat_thread_platform *platform) {
    return &platform->sleep_mutex;
}

pthread_cond_t *nat_thread_platform_sleep_cond(struct nat_thread_platform *platform) {
    return &platform->sleep_cond;
}

pthread_mutex_t *nat_thread_platform_join_mutex(struct nat_thread_platform *platform) {
    return &platform->join_mutex;
}

pthread_cond_t *nat_thread_platform_join_cond(struct nat_thread_platform *platform) {
    return &platform->join_cond;
}

// Completion wakes every joiner. An interrupted joiner also uses this
// callback, so each waiter rechecks its own interrupts and target.
void nat_thread_platform_wake_joiners(void *argument) {
    struct nat_thread_platform *platform = argument;
    pthread_mutex_lock(&platform->join_mutex);
    pthread_cond_broadcast(&platform->join_cond);
    pthread_mutex_unlock(&platform->join_mutex);
}

// Binds the platform state to the calling native thread.
void nat_thread_platform_attach(struct nat_thread_platform *platform, void **current_exception) {
    platform->current_exception = current_exception;
#ifdef __APPLE__
    platform->mach_port = mach_thread_self();
#endif
}

// The saved registers to scan, and the exception the thread was raising.
void nat_thread_platform_saved_state(struct nat_thread_platform *platform, void **start, void **end, void **exception) {
    *start = &platform->context;
#ifdef __APPLE__
    *end = (char *)&platform->machine_context + sizeof(platform->machine_context);
#else
    *end = (char *)&platform->context + sizeof(platform->context);
#endif
    *exception = platform->current_exception ? *platform->current_exception : NULL;
}

// The calling thread's stack: `start` is its high end, `end` its low end.
void nat_thread_current_stack(void **start, void **end) {
    pthread_t self = pthread_self();
#ifdef __APPLE__
    char *top = pthread_get_stackaddr_np(self);
    size_t size = pthread_get_stacksize_np(self);
    *start = top;
    *end = top - size + 8;
#else
    pthread_attr_t attributes;
    void *low;
    size_t size;
    pthread_getattr_np(self, &attributes);
    pthread_attr_getstack(&attributes, &low, &size);
    pthread_attr_destroy(&attributes);
    *start = (char *)low + size;
    *end = low;
#endif
}

// Stops the thread for a collection. On macOS this suspends it and saves
// its registers directly; elsewhere the suspend signal handler saves them
// and marks it suspended.
// macOS writes through suspend_status.
// NOLINTNEXTLINE(readability-non-const-parameter)
void nat_thread_platform_suspend(struct nat_thread_platform *platform, pthread_t handle, uint32_t *suspend_status, void *thread) {
#ifdef __APPLE__
    (void)handle;
    kern_return_t result;
    do {
        result = thread_suspend(platform->mach_port);
    } while (result == KERN_ABORTED);
    // thread_suspend doesn't save registers, and a live object may be only
    // in a register while the thread is blocked in native code.
#if defined(__arm64__)
    mach_msg_type_number_t count = ARM_THREAD_STATE64_COUNT;
    if (thread_get_state(platform->mach_port, ARM_THREAD_STATE64, (thread_state_t)&platform->machine_context.__ss, &count) != KERN_SUCCESS)
        abort();
    nat_rust_thread_set_end_of_stack(thread, (void *)arm_thread_state64_get_sp(platform->machine_context.__ss));
    count = ARM_NEON_STATE64_COUNT;
    thread_get_state(platform->mach_port, ARM_NEON_STATE64, (thread_state_t)&platform->machine_context.__ns, &count);
#else
    mach_msg_type_number_t count = x86_THREAD_STATE64_COUNT;
    if (thread_get_state(platform->mach_port, x86_THREAD_STATE64, (thread_state_t)&platform->machine_context.__ss, &count) != KERN_SUCCESS)
        abort();
    nat_rust_thread_set_end_of_stack(thread, (void *)platform->machine_context.__ss.__rsp);
    count = x86_FLOAT_STATE64_COUNT;
    thread_get_state(platform->mach_port, x86_FLOAT_STATE64, (thread_state_t)&platform->machine_context.__fs, &count);
#endif
    __atomic_store_n(suspend_status, SUSPEND_SUSPENDED, __ATOMIC_SEQ_CST);
#else
    (void)platform;
    (void)suspend_status;
    (void)thread;
    pthread_kill(handle, gc_suspend_signal);
#endif
}

// macOS writes through suspend_status.
// NOLINTNEXTLINE(readability-non-const-parameter)
void nat_thread_platform_resume(struct nat_thread_platform *platform, pthread_t handle, uint32_t *suspend_status) {
#ifdef __APPLE__
    (void)handle;
    kern_return_t result;
    do {
        result = thread_resume(platform->mach_port);
    } while (result == KERN_ABORTED);
    __atomic_store_n(suspend_status, SUSPEND_RUNNING, __ATOMIC_SEQ_CST);
#else
    (void)platform;
    (void)suspend_status;
    pthread_kill(handle, gc_resume_signal);
#endif
}

#if !defined(__APPLE__)
// The suspend signal saves registers and parks the thread until resumed.
static void gc_signal_handler(int signal, siginfo_t *info, void *ucontext) {
    (void)info;
    void *thread = nat_rust_thread_current();
    if (!thread)
        return;
    uint32_t *status = nat_rust_thread_suspend_status(thread);
    if (signal == gc_suspend_signal) {
        struct nat_thread_platform *platform = nat_rust_thread_platform(thread);
        // sigaction supplies a ucontext_t and POSIX permits memcpy in signal handlers.
        // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
        memcpy(&platform->context, ucontext, sizeof(ucontext_t));
#if defined(__x86_64__)
        nat_rust_thread_set_end_of_stack(thread, (void *)platform->context.uc_mcontext.gregs[REG_RSP]);
#elif defined(__linux__) && defined(__aarch64__)
        nat_rust_thread_set_end_of_stack(thread, (void *)platform->context.uc_mcontext.sp);
#endif
        // Block resume until sigsuspend atomically unmasks it and sleeps.
        // A fast collector can otherwise resume us before we call pause().
        int saved_errno = errno;
        sigset_t mask;
        sigfillset(&mask);
        sigdelset(&mask, gc_resume_signal);
        __atomic_store_n(status, SUSPEND_SUSPENDED, __ATOMIC_SEQ_CST);
        while (__atomic_load_n(status, __ATOMIC_SEQ_CST) == SUSPEND_SUSPENDED)
            sigsuspend(&mask);
        errno = saved_errno;
        return;
    }
    __atomic_store_n(status, SUSPEND_RUNNING, __ATOMIC_SEQ_CST);
}
#endif

static void sigint_handler(int signal, siginfo_t *info, void *context) {
    (void)signal;
    (void)info;
    (void)context;
    static const char message[] = "Interrupt\n";
    if (write(STDOUT_FILENO, message, sizeof(message) - 1) == -1)
        abort();
    exit(128 + SIGINT);
}

static void noop_handler(int signal, siginfo_t *info, void *context) {
    (void)signal;
    (void)info;
    (void)context;
}

static void trap_signal(int signal, void (*handler)(int, siginfo_t *, void *)) {
    struct sigaction action = { 0 };
    action.sa_sigaction = handler;
    sigemptyset(&action.sa_mask);
#ifndef __APPLE__
    if (signal == gc_suspend_signal)
        sigaddset(&action.sa_mask, gc_resume_signal);
#endif
    action.sa_flags = SA_SIGINFO;
    if (sigaction(signal, &action, NULL) == -1)
        abort();
}

static uint32_t pending_signals;
static volatile sig_atomic_t signal_wake_fd;

void nat_set_signal_wake_fd(int fd) {
    signal_wake_fd = fd;
}

static void ruby_signal_handler(int signal, siginfo_t *info, void *context) {
    (void)info;
    (void)context;
    int error = errno;
    __atomic_fetch_or(&pending_signals, (uint32_t)1 << signal, __ATOMIC_RELEASE);
    // The nonblocking wake pipe makes select return. A full pipe already
    // has a wakeup waiting. Ruby code only runs at a main-thread checkpoint.
    ssize_t written = write(signal_wake_fd, "!", 1);
    (void)written;
    errno = error;
}

int nat_take_pending_signal(void) {
    uint32_t pending = __atomic_load_n(&pending_signals, __ATOMIC_ACQUIRE);
    if (!pending)
        return 0;
    int signal = __builtin_ctz(pending);
    __atomic_fetch_and(&pending_signals, ~((uint32_t)1 << signal), __ATOMIC_ACQ_REL);
    return signal;
}

// Reproduce the wait status of an uncaught SignalException. A return is
// possible for a signal the system ignores or for an invalid signal.
void nat_terminate_with_signal(int signal) {
    struct sigaction action = { 0 };
    action.sa_handler = SIG_DFL;
    sigemptyset(&action.sa_mask);
    (void)sigaction(signal, &action, NULL);

    sigset_t unblock;
    sigemptyset(&unblock);
    if (sigaddset(&unblock, signal) == 0)
        pthread_sigmask(SIG_UNBLOCK, &unblock, NULL);
    raise(signal);
}

int nat_set_signal_handler(int signal, int disposition) {
    struct sigaction action = { 0 };
    sigemptyset(&action.sa_mask);
    switch (disposition) {
    case 1:
        action.sa_handler = SIG_IGN;
        break;
    case 2:
        action.sa_handler = SIG_DFL;
        break;
    case 3:
        if (signal == SIGINT) {
            action.sa_flags = SA_SIGINFO;
            action.sa_sigaction = sigint_handler;
        } else if (signal == SIGPIPE) {
            action.sa_flags = SA_SIGINFO;
            action.sa_sigaction = noop_handler;
        } else {
            action.sa_handler = SIG_DFL;
        }
        break;
    default:
        action.sa_flags = SA_SIGINFO;
        action.sa_sigaction = ruby_signal_handler;
        break;
    }
    return sigaction(signal, &action, NULL) == -1 ? errno : 0;
}

// Interrupt an extension's blocking syscall without changing Ruby signal
// state. The caller holds the target's sleep lock for the callback.
void nat_thread_interrupt_io(void *handle) {
    pthread_kill(*(pthread_t *)handle, SIGVTALRM);
}

void nat_install_signal_handlers(int wake_fd) {
    trap_signal(SIGVTALRM, noop_handler);
    signal_wake_fd = wake_fd;
    trap_signal(SIGINT, sigint_handler);
    trap_signal(SIGPIPE, noop_handler);
#if !defined(__APPLE__)
    gc_suspend_signal = SIGRTMIN;
    gc_resume_signal = SIGRTMIN + 1;
    trap_signal(gc_suspend_signal, gc_signal_handler);
    trap_signal(gc_resume_signal, gc_signal_handler);
#endif
}
