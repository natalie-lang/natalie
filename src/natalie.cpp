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
    Rust::record_default_coercion_hooks(env);
    ThreadObject::finish_main_thread_setup(env, start_of_stack);
    trap_signal(SIGINT, sigint_handler);
    trap_signal(SIGPIPE, sigpipe_handler);
#if !defined(__APPLE__)
    trap_signal(SIGUSR1, gc_signal_handler);
    trap_signal(SIGUSR2, gc_signal_handler);
#endif
}

extern "C" void nat_rust_enable_gc() noexcept {
    Heap::the().gc_enable();
}

extern "C" void nat_rust_print_heap() noexcept {
    Heap::the().dump();
}

void arg_spread(Env *env, const Args &args, const char *arrangement, ...) {
    va_list va_args;
    va_start(va_args, arrangement);
    size_t len = strlen(arrangement);
    size_t arg_index = 0;
    bool optional = false;
    for (size_t i = 0; i < len; i++) {
        if (arg_index >= args.size() && optional)
            break;
        char c = arrangement[i];
        switch (c) {
        case '|':
            optional = true;
            break;
        case 'o': {
            Object **obj_ptr = va_arg(va_args, Object **); // NOLINT(clang-analyzer-valist.Uninitialized) bug in clang-tidy?
            if (arg_index >= args.size()) env->raise("ArgumentError", "wrong number of arguments (given {}, expected {})", args.size(), arg_index + 1);
            Object *obj = args[arg_index++].object();
            *obj_ptr = obj;
            break;
        }
        case 'i': {
            int *int_ptr = va_arg(va_args, int *); // NOLINT(clang-analyzer-valist.Uninitialized) bug in clang-tidy?
            if (arg_index >= args.size()) env->raise("ArgumentError", "wrong number of arguments (given {}, expected {})", args.size(), arg_index + 1);
            Value obj = args[arg_index++];
            obj.assert_integer(env);
            *int_ptr = obj.integer().to_nat_int_t();
            break;
        }
        case 's': {
            const char **str_ptr = va_arg(va_args, const char **); // NOLINT(clang-analyzer-valist.Uninitialized) bug in clang-tidy?
            if (arg_index >= args.size()) env->raise("ArgumentError", "wrong number of arguments (given {}, expected {})", args.size(), arg_index + 1);
            Value obj = args[arg_index++];
            if (obj == Value::nil()) {
                *str_ptr = nullptr;
            } else {
                obj.assert_type(env, Object::Type::String, "String");
            }
            *str_ptr = obj.as_string()->c_str();
            break;
        }
        case 'b': {
            bool *bool_ptr = va_arg(va_args, bool *); // NOLINT(clang-analyzer-valist.Uninitialized) bug in clang-tidy?
            if (arg_index >= args.size()) env->raise("ArgumentError", "wrong number of arguments (given {}, expected {})", args.size(), arg_index + 1);
            Value obj = args[arg_index++];
            *bool_ptr = obj.is_truthy();
            break;
        }
        case 'v': {
            void **void_ptr = va_arg(va_args, void **); // NOLINT(clang-analyzer-valist.Uninitialized) bug in clang-tidy?
            if (arg_index >= args.size()) env->raise("ArgumentError", "wrong number of arguments (given {}, expected {})", args.size(), arg_index + 1);
            Value obj = args[arg_index++];
            obj = obj->ivar_get(env, "@_ptr"_s);
            assert(obj.type() == Object::Type::VoidP);
            *void_ptr = void_p_pointer(obj);
            break;
        }
        default:
            fprintf(stderr, "Unknown arg spread arrangement specifier: %%%c", c);
            abort();
        }
    }
    va_end(va_args);
}

std::pair<Value, Value> coerce(Env *env, Value lhs, Value rhs, CoerceInvalidReturnValueMode invalid_return_value_mode) {
    auto coerce_symbol = "coerce"_s;
    if (lhs.respond_to(env, coerce_symbol)) {
        Value coerced = lhs.send(env, coerce_symbol, { rhs });
        if (!coerced.is_array() || coerced.as_array()->size() != 2) {
            if (invalid_return_value_mode == CoerceInvalidReturnValueMode::Raise)
                env->raise("TypeError", "coerce must return [x, y]");
            else
                return { rhs, lhs };
        }
        lhs = (*coerced.as_array())[0];
        rhs = (*coerced.as_array())[1];
        return { lhs, rhs };
    } else {
        return { rhs, lhs };
    }
}

Block *to_block(Env *env, Value proc_or_nil) {
    if (proc_or_nil.is_nil()) {
        return nullptr;
    }
    return proc_block(proc_or_nil->to_proc(env));
}

// https://stackoverflow.com/a/26852210/197498
FILE *popen2(const char *command, const char *type, pid_t &pid) {
    pid_t child_pid;
    int fd[2];
    if (pipe(fd) != 0) {
        fprintf(stderr, "Unable to open pipe (errno=%d)", errno);
        abort();
    }

    const int read = 0;
    const int write = 1;

    const bool is_read = strcmp(type, "r") == 0;

    if ((child_pid = fork()) == -1) {
        perror("fork");
        clean_up_and_exit(1);
    }

    // child process
    if (child_pid == 0) {
        if (is_read) {
            close(fd[read]); // close the READ end of the pipe since the child's fd is write-only
            dup2(fd[write], STDOUT_FILENO); // redirect stdout to pipe
        } else {
            close(fd[write]); // close the WRITE end of the pipe since the child's fd is read-only
            dup2(fd[read], STDIN_FILENO); // redirect stdin to pipe
        }

        setpgid(child_pid, child_pid); // needed so negative PIDs can kill children of /bin/sh
        execl("/bin/sh", "/bin/sh", "-c", command, NULL);
        clean_up_and_exit(0);
    } else {
        if (is_read) {
            close(fd[write]); // close the WRITE end of the pipe since parent's fd is read-only
        } else {
            close(fd[read]); // close the READ end of the pipe since parent's fd is write-only
        }
    }

    pid = child_pid;

    if (is_read)
        return fdopen(fd[read], "r");

    return fdopen(fd[write], "w");
}

// https://stackoverflow.com/a/26852210/197498
int pclose2(FILE *fp, pid_t pid) {
    int stat;

    fclose(fp);
    while (waitpid(pid, &stat, 0) == -1) {
        if (errno != EINTR) {
            stat = -1;
            break;
        }
    }

    return stat;
}

void set_status_object(Env *env, pid_t pid, int status) {
    auto status_obj = GlobalEnv::the()->Object()->const_fetch("Process"_s).as_module()->const_fetch("Status"_s).send(env, "new"_s);
    status_obj->ivar_set(env, "@to_i"_s, Value::integer(status));
    status_obj->ivar_set(env, "@exitstatus"_s, Value::integer(WEXITSTATUS(status)));
    status_obj->ivar_set(env, "@pid"_s, Value::integer(pid));
    env->global_set("$?"_s, status_obj, true);
}

extern "C" [[noreturn]] void nat_rust_clean_up_and_exit(int status) {
    clean_up_and_exit(status);
    __builtin_unreachable();
}

void clean_up_and_exit(int status) {
    if (ThreadObject::i_am_main()) {
        ThreadObject::terminate_all(GlobalEnv::the()->main_env());
        if (Heap::the().collect_all_at_exit()) {
            delete &Heap::the();
            nat_rust_profiler_free();
        }
    }
    exit(status);
}

Value bool_object(bool b) {
    if (b)
        return Value::True();
    else
        return Value::False();
}

int hex_char_to_decimal_value(char c) {
    if (c >= '0' && c <= '9') {
        return c - '0';
    } else if (c >= 'a' && c <= 'f') {
        return c - 'a' + 10;
    } else if (c >= 'A' && c <= 'F') {
        return c - 'A' + 10;
    } else {
        return -1;
    }
};

int pipe2(int pipefd[2], int flags) {
    if (flags & (~O_NONBLOCK & ~O_CLOEXEC))
        NAT_NOT_YET_IMPLEMENTED("Extra flags passed to our pipe2 that aren't supported.");

#ifdef __APPLE__
    if (pipe(pipefd) == -1)
        return -1;

    if (flags & O_NONBLOCK) {
        if (fcntl(pipefd[0], F_SETFL, O_NONBLOCK) == -1 || fcntl(pipefd[1], F_SETFL, O_NONBLOCK) == -1) {
            close(pipefd[0]);
            close(pipefd[1]);
            return -1;
        }
    }

    if (flags & O_CLOEXEC) {
        if (fcntl(pipefd[0], F_SETFD, O_CLOEXEC) == -1 || fcntl(pipefd[1], F_SETFD, O_CLOEXEC) == -1) {
            close(pipefd[0]);
            close(pipefd[1]);
            return -1;
        }
    }

    return 0;
#else
    return ::pipe2(pipefd, flags);
#endif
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
