// The collector's lock. It is recursive because runtime code that holds it
// can allocate, and allocating takes it again.
#ifdef __APPLE__
#include <os/lock.h>

static os_unfair_lock gc_mutex = OS_UNFAIR_LOCK_INIT;

static void lock_gc_mutex(void) {
    os_unfair_lock_lock(&gc_mutex);
}

static void unlock_gc_mutex(void) {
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
#else
    pthread_mutex_init(&gc_mutex, NULL);
#endif
    if (--gc_lock_depth != 0)
        lock_gc_mutex();
}
