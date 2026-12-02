// Compiles minicoro and wraps the calls that touch its structs (creating a
// coroutine, reading its user data) and the AddressSanitizer stack-switch
// hooks, so Rust never depends on those layouts or on how it was built.
#define MINICORO_IMPL
#include "minicoro/minicoro.h"

#include <stddef.h>

#ifdef __SANITIZE_ADDRESS__
void __sanitizer_start_switch_fiber(void **fake_stack_save, const void *bottom, size_t size);
void __sanitizer_finish_switch_fiber(void *fake_stack_save, const void **bottom_old, size_t *size_old);
void *__asan_get_current_fake_stack(void);
#endif

// Creates a suspended coroutine that runs entry(user_data) on a fresh stack,
// storing the stack's high address. Null on failure.
mco_coro *nat_fiber_coroutine_create(void (*entry)(void *), void *user_data, size_t stack_size, void **stack_start) {
    mco_desc desc = mco_desc_init((void (*)(mco_coro *))entry, stack_size);
    desc.user_data = user_data;
    mco_coro *coroutine = NULL;
    if (mco_create(&coroutine, &desc) != MCO_SUCCESS)
        return NULL;
    *stack_start = (char *)coroutine->stack_base + coroutine->stack_size;
    return coroutine;
}

// minicoro passes the coroutine to the entry; this reads back its user data.
void *nat_fiber_coroutine_user_data(void *coroutine) {
    return ((mco_coro *)coroutine)->user_data;
}

void nat_fiber_start_switch(void **fake_stack_save, const void *bottom, size_t size) {
#ifdef __SANITIZE_ADDRESS__
    __sanitizer_start_switch_fiber(fake_stack_save, bottom, size);
#else
    (void)fake_stack_save;
    (void)bottom;
    (void)size;
#endif
}

// AddressSanitizer writes through size_old in sanitized builds.
// NOLINTNEXTLINE(readability-non-const-parameter)
void nat_fiber_finish_switch(void *fake_stack, void **bottom_old, size_t *size_old) {
#ifdef __SANITIZE_ADDRESS__
    __sanitizer_finish_switch_fiber(fake_stack, (const void **)bottom_old, size_old);
#else
    (void)fake_stack;
    (void)bottom_old;
    (void)size_old;
#endif
}

void *nat_fiber_current_fake_stack(void) {
#ifdef __SANITIZE_ADDRESS__
    return __asan_get_current_fake_stack();
#else
    return NULL;
#endif
}

int nat_fiber_sanitized(void) {
#ifdef __SANITIZE_ADDRESS__
    return 1;
#else
    return 0;
#endif
}
