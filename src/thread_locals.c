// Per-native-thread runtime state: the Ruby Thread running on this native
// thread, the active fiber's argument stack, and the exception being raised.
#include <stddef.h>

static _Thread_local void *current_thread = NULL;
static _Thread_local void *current_arg_stack = NULL;
static _Thread_local void *current_exception = NULL;

void *nat_rust_thread_current(void) {
    return current_thread;
}

void nat_rust_set_thread_current(void *thread) {
    current_thread = thread;
}

void *nat_rust_current_arg_stack(void) {
    return current_arg_stack;
}

void nat_rust_set_current_arg_stack(void *stack) {
    current_arg_stack = stack;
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
