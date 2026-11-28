#include "natalie.hpp"
#include "natalie/forward.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/value.hpp"
#include <algorithm>
#include <math.h>
#include <stdarg.h>
#include <sys/wait.h>

namespace Natalie {

// The startup steps that stay in C++ until the collector moves: the default
// coercion hooks, the main thread's stack and native handles, and the
// signal handlers.
extern "C" void nat_rust_start_main_thread(Env *env, void *start_of_stack) noexcept {
    ThreadObject::finish_main_thread_setup(env, start_of_stack);
    trap_signal(SIGINT, sigint_handler);
    trap_signal(SIGPIPE, sigpipe_handler);
#if !defined(__APPLE__)
    trap_signal(SIGUSR1, gc_signal_handler);
    trap_signal(SIGUSR2, gc_signal_handler);
#endif
}

extern "C" [[noreturn]] void nat_rust_clean_up_and_exit(int status) {
    clean_up_and_exit(status);
    __builtin_unreachable();
}

void clean_up_and_exit(int status) {
    if (ThreadObject::i_am_main()) {
        ThreadObject::terminate_all(GlobalEnv::the()->main_env());
        if (nat_rust_heap_release_at_exit())
            nat_rust_profiler_free();
    }
    exit(status);
}

void trap_signal(int signal, void (*handler)(int, siginfo_t *, void *)) {
    struct sigaction sa;
    sa.sa_sigaction = handler;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_SIGINFO;

    if (sigaction(signal, &sa, nullptr) == -1) {
        printf("Failed to trap %d\n", signal);
        exit(1);
    }
}

void gc_signal_handler(int signal, siginfo_t *, void *ucontext) {
    auto thread = ThreadObject::current();
    if (!thread || thread->is_main()) return;

    switch (signal) {
    case SIGUSR1: {
        auto ctx = thread->get_context();
        if (!ctx) {
            char msg[] = "Fatal: Could not get pointer for thread context.";
            assert(::write(STDERR_FILENO, msg, sizeof(msg)) != -1);
            abort();
        }
        memcpy(ctx, ucontext, sizeof(ucontext_t));
        thread->set_suspend_status(ThreadObject::SuspendStatus::Suspended);

#if defined(__x86_64__) && !defined(__APPLE__)
        thread->set_end_of_stack(reinterpret_cast<void *>(ctx->uc_mcontext.gregs[REG_RSP]));
#endif

#ifdef NAT_DEBUG_THREADS
        char msg[] = "THREAD DEBUG: Thread suspended\n";
        assert(::write(STDERR_FILENO, msg, sizeof(msg)) != -1);
#endif
        pause();
        thread->set_suspend_status(ThreadObject::SuspendStatus::Running);
        break;
    }
    case SIGUSR2:
#ifdef NAT_DEBUG_THREADS
        char msg2[] = "THREAD DEBUG: Thread resumed\n";
        assert(::write(STDERR_FILENO, msg2, sizeof(msg2)) != -1);
#endif
        thread->set_suspend_status(ThreadObject::SuspendStatus::Running);
        break;
    }
}

void sigint_handler(int, siginfo_t *, void *) {
    const char *msg = "Interrupt\n";
    auto bytes_written = write(STDOUT_FILENO, msg, strlen(msg));
    if (bytes_written == -1) abort();
    exit(128 + SIGINT);
}

void sigpipe_handler(int, siginfo_t *, void *) {
    // TODO: do something here?
}

}
