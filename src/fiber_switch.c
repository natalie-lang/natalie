// Compiles minicoro and wraps the calls that touch its structs (creating a
// coroutine, reading its user data) and the AddressSanitizer stack-switch
// hooks, so Rust never depends on those layouts or on how it was built.
#define MINICORO_IMPL
// Map stacks separately so short-lived enumerator fibers don't leave
// megabyte-sized, zero-filled allocations in the process heap.
#define MCO_USE_VMEM_ALLOCATOR
#include "minicoro/minicoro.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define NAT_FIBER_ASAN
#endif
#endif
#if defined(__SANITIZE_ADDRESS__)
#define NAT_FIBER_ASAN
#endif

#ifdef NAT_FIBER_ASAN
void __sanitizer_start_switch_fiber(void **fake_stack_save, const void *bottom, size_t size);
void __sanitizer_finish_switch_fiber(void *fake_stack_save, const void **bottom_old, size_t *size_old);
void *__asan_get_current_fake_stack(void);
#endif

size_t nat_fiber_stack_size(void);

// Creates a suspended coroutine that runs entry(user_data) on a fresh stack,
// storing the stack's high address. Null on failure.
mco_coro *nat_fiber_coroutine_create(void (*entry)(void *), void *user_data, size_t *stack_size, void **stack_start) {
    mco_desc desc = mco_desc_init((void (*)(mco_coro *))entry, nat_fiber_stack_size());
    desc.user_data = user_data;
    mco_coro *coroutine = NULL;
    if (mco_create(&coroutine, &desc) != MCO_SUCCESS)
        return NULL;
    *stack_size = coroutine->stack_size;
    *stack_start = (char *)coroutine->stack_base + coroutine->stack_size;
    return coroutine;
}

// minicoro passes the coroutine to the entry; this reads back its user data.
void *nat_fiber_coroutine_user_data(void *coroutine) {
    return ((mco_coro *)coroutine)->user_data;
}

void *nat_fiber_coroutine_stack_bottom(mco_coro *coroutine) {
    return coroutine->stack_base;
}

void *nat_rust_machine_stack_bottom(void);

int ruby_stack_check(void) {
#ifdef NAT_FIBER_ASAN
    const size_t reserve = 128 * 1024;
#else
    const size_t reserve = 16 * 1024;
#endif
    // The supported machine stacks grow down. The frame address stays on
    // the machine stack even when ASan moves local variables to a fake stack.
    uintptr_t bottom = (uintptr_t)nat_rust_machine_stack_bottom();
    uintptr_t here = (uintptr_t)__builtin_frame_address(0);
    return bottom && (here <= bottom || here - bottom < reserve);
}

// Each coroutine has a context of its own. A null coroutine denotes the
// owning thread's root context, which runs on the native thread stack.
static _Thread_local _mco_ctxbuf root_context;

static _mco_ctxbuf *fiber_context(mco_coro *coroutine) {
    return coroutine ? &((_mco_context *)coroutine->context)->ctx : &root_context;
}

void nat_fiber_switch(mco_coro *from, mco_coro *to, bool terminated) {
    if (from)
        from->state = terminated ? MCO_DEAD : MCO_SUSPENDED;
    if (to)
        to->state = MCO_RUNNING;

    // The Ruby runtime owns the return destination. minicoro's resume/yield
    // API ties it to the caller of mco_resume.
    _mco_switch(fiber_context(from), fiber_context(to));
}

void nat_gc_scan_memory(void *visitor, const void *start, const void *end, void *fake_stack);

// A suspended context can hold Ruby references in callee-saved registers.
void *nat_fiber_context(mco_coro *coroutine) {
    return fiber_context(coroutine);
}

void nat_fiber_scan_context(void *visitor, const void *saved_context, void *fake_stack) {
    const _mco_ctxbuf *context = saved_context;
    nat_gc_scan_memory(visitor, context, context + 1, fake_stack);
}

void nat_fiber_start_switch(void **fake_stack_save, const void *bottom, size_t size) {
#ifdef NAT_FIBER_ASAN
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
#ifdef NAT_FIBER_ASAN
    __sanitizer_finish_switch_fiber(fake_stack, (const void **)bottom_old, size_old);
#else
    (void)fake_stack;
    (void)bottom_old;
    (void)size_old;
#endif
}

void *nat_fiber_current_fake_stack(void) {
#ifdef NAT_FIBER_ASAN
    return __asan_get_current_fake_stack();
#else
    return NULL;
#endif
}

int nat_fiber_sanitized(void) {
#ifdef NAT_FIBER_ASAN
    return 1;
#else
    return 0;
#endif
}
