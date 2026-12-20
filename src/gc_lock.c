// The collector's lock. It is recursive because runtime code that holds it
// can allocate, and allocating takes it again.
#ifdef __APPLE__
#include <os/lock.h>

#if defined(__aarch64__) && __has_include(<os/os_sync_wait_on_address.h>)
#define NAT_GC_ADDRESS_WAIT
#include <errno.h>
#include <os/os_sync_wait_on_address.h>
#include <stdatomic.h>

// A short critical section often finishes before a waiter can park. Try
// the uncontended path briefly, then use compare-and-wait so a release
// between checking the state and sleeping cannot be missed.
enum { GC_FREE,
    GC_HELD,
    GC_CONTENDED };
static _Alignas(128) atomic_uint gc_state;

static inline int try_acquire_gc(void) {
    unsigned expected = GC_FREE;
    return atomic_compare_exchange_strong_explicit(&gc_state, &expected, GC_HELD, memory_order_acquire, memory_order_relaxed);
}

static void lock_gc_state(void) __attribute__((availability(macos, introduced = 14.4)));
static void lock_gc_state(void) {
    if (try_acquire_gc())
        return;
    for (unsigned i = 0; i < 1024; ++i) {
        for (unsigned j = 0; j < 4; ++j)
            __asm__ volatile("yield");
        if (atomic_load_explicit(&gc_state, memory_order_relaxed) == GC_FREE && try_acquire_gc())
            return;
    }

    // A woken waiter takes ownership in GC_CONTENDED so that its unlock
    // wakes the next sleeper, even if a new arrival acquired the lock first.
    int saved_errno = errno;
    while (atomic_exchange_explicit(&gc_state, GC_CONTENDED, memory_order_acquire) != GC_FREE)
        os_sync_wait_on_address(&gc_state, GC_CONTENDED, sizeof(gc_state), OS_SYNC_WAIT_ON_ADDRESS_NONE);
    errno = saved_errno;
}
#endif

static os_unfair_lock gc_mutex = OS_UNFAIR_LOCK_INIT;

static void lock_gc_mutex(void) {
#ifdef NAT_GC_ADDRESS_WAIT
    if (__builtin_available(macOS 14.4, *)) {
        lock_gc_state();
        return;
    }
#endif
    os_unfair_lock_lock(&gc_mutex);
}

static void unlock_gc_mutex(void) {
#ifdef NAT_GC_ADDRESS_WAIT
    if (__builtin_available(macOS 14.4, *)) {
        if (atomic_exchange_explicit(&gc_state, GC_FREE, memory_order_release) == GC_CONTENDED) {
            int saved_errno = errno;
            os_sync_wake_by_address_any(&gc_state, sizeof(gc_state), OS_SYNC_WAKE_BY_ADDRESS_NONE);
            errno = saved_errno;
        }
        return;
    }
#endif
    os_unfair_lock_unlock(&gc_mutex);
}
#else
#include <pthread.h>

static pthread_mutex_t gc_mutex = PTHREAD_MUTEX_INITIALIZER;

static void lock_gc_mutex(void) {
    pthread_mutex_lock(&gc_mutex);
}

static void unlock_gc_mutex(void) {
    pthread_mutex_unlock(&gc_mutex);
}
#endif

static _Thread_local unsigned int gc_lock_depth;

int nat_rust_gc_lock_held(void) {
    return gc_lock_depth != 0;
}

void nat_rust_gc_lock(void) {
    if (gc_lock_depth == 0)
        lock_gc_mutex();
    ++gc_lock_depth;
}

void nat_rust_gc_unlock(void) {
    if (--gc_lock_depth == 0)
        unlock_gc_mutex();
}

// Discard the acquisition held across fork, preserving any outer guards.
void nat_rust_gc_reset_lock_after_fork(void) {
#ifdef __APPLE__
    gc_mutex = (os_unfair_lock)OS_UNFAIR_LOCK_INIT;
#ifdef NAT_GC_ADDRESS_WAIT
    atomic_store_explicit(&gc_state, GC_FREE, memory_order_relaxed);
#endif
#else
    pthread_mutex_init(&gc_mutex, NULL);
#endif
    if (--gc_lock_depth != 0)
        lock_gc_mutex();
}
