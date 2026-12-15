// The platform side of threads: stack bounds, the native handles and locks
// each Ruby Thread owns, and suspending a thread so the collector can scan
// its stack and registers (Mach thread calls on macOS, signals elsewhere).
#if !defined(__APPLE__)
#define _GNU_SOURCE
#endif

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifdef __APPLE__
#include <mach/mach.h>
#else
#include <sys/ucontext.h>
#endif

enum {
    SUSPEND_LAUNCHING = 0,
    SUSPEND_RUNNING = 1,
    SUSPEND_SUSPENDED = 2,
};

struct nat_thread_platform {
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
};

void *nat_rust_thread_current(void);
void *nat_rust_thread_main_pointer(void);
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

struct nat_thread_platform *nat_thread_platform_create(void) {
    struct nat_thread_platform *platform = calloc(1, sizeof(struct nat_thread_platform));
    if (!platform)
        return NULL;
#ifdef __APPLE__
    platform->context.uc_mcontext = &platform->machine_context;
    platform->context.uc_mcsize = sizeof(platform->machine_context);
#endif
    pthread_mutex_init(&platform->interrupt_mutex, NULL);
    pthread_mutex_init(&platform->sleep_mutex, NULL);
    pthread_cond_init(&platform->sleep_cond, NULL);
    return platform;
}

void nat_thread_platform_destroy(struct nat_thread_platform *platform) {
    pthread_mutex_destroy(&platform->interrupt_mutex);
    pthread_mutex_destroy(&platform->sleep_mutex);
    pthread_cond_destroy(&platform->sleep_cond);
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
// its registers directly; elsewhere the thread's SIGUSR1 handler saves them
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
    pthread_kill(handle, SIGUSR1);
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
    pthread_kill(handle, SIGUSR2);
#endif
}

#if !defined(__APPLE__)
// SIGUSR1 saves the thread's registers and parks it until SIGUSR2.
static void gc_signal_handler(int signal, siginfo_t *info, void *ucontext) {
    (void)info;
    void *thread = nat_rust_thread_current();
    if (!thread || thread == nat_rust_thread_main_pointer())
        return;
    uint32_t *status = nat_rust_thread_suspend_status(thread);
    if (signal == SIGUSR1) {
        struct nat_thread_platform *platform = nat_rust_thread_platform(thread);
        // sigaction supplies a ucontext_t and POSIX permits memcpy in signal handlers.
        // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
        memcpy(&platform->context, ucontext, sizeof(ucontext_t));
#if defined(__x86_64__)
        nat_rust_thread_set_end_of_stack(thread, (void *)platform->context.uc_mcontext.gregs[REG_RSP]);
#elif defined(__linux__) && defined(__aarch64__)
        nat_rust_thread_set_end_of_stack(thread, (void *)platform->context.uc_mcontext.sp);
#endif
        __atomic_store_n(status, SUSPEND_SUSPENDED, __ATOMIC_SEQ_CST);
        pause();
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

static void sigpipe_handler(int signal, siginfo_t *info, void *context) {
    (void)signal;
    (void)info;
    (void)context;
}

static void trap_signal(int signal, void (*handler)(int, siginfo_t *, void *)) {
    struct sigaction action = { 0 };
    action.sa_sigaction = handler;
    sigemptyset(&action.sa_mask);
    action.sa_flags = SA_SIGINFO;
    if (sigaction(signal, &action, NULL) == -1)
        abort();
}

void nat_install_signal_handlers(void) {
    trap_signal(SIGINT, sigint_handler);
    trap_signal(SIGPIPE, sigpipe_handler);
#if !defined(__APPLE__)
    trap_signal(SIGUSR1, gc_signal_handler);
    trap_signal(SIGUSR2, gc_signal_handler);
#endif
}
