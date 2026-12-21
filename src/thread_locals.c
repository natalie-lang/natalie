// Per-native-thread runtime state: the Ruby Thread running on this native
// thread, the active fiber's argument stack, and the exception being raised.
#include <stddef.h>

struct argument_context {
    void *thread;
    void *stack;
};
static _Thread_local struct argument_context current;
static _Thread_local void *current_exception = NULL;

struct argument_context nat_rust_argument_context(void) {
    return current;
}

void *nat_rust_thread_current(void) {
    return current.thread;
}

void nat_rust_set_thread_current(void *thread) {
    current.thread = thread;
}

void *nat_rust_current_arg_stack(void) {
    return current.stack;
}

void nat_rust_set_current_arg_stack(void *stack) {
    current.stack = stack;
}

void *nat_rust_thread_current_exception(void) {
    return current_exception;
}

void nat_rust_set_thread_current_exception(void *exception) {
    current_exception = exception;
}

// This native thread's exception slot, which the collector reads for a
// suspended thread.
void **nat_rust_thread_current_exception_slot(void) {
    return &current_exception;
}
