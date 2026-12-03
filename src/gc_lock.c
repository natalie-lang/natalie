// The collector's lock. It is recursive because runtime code that holds it
// can allocate, and allocating takes it again.
#include <pthread.h>

static pthread_mutex_t gc_mutex = PTHREAD_MUTEX_INITIALIZER;
static _Thread_local unsigned int gc_lock_depth;

void nat_rust_gc_lock(void) {
    if (gc_lock_depth == 0)
        pthread_mutex_lock(&gc_mutex);
    ++gc_lock_depth;
}

void nat_rust_gc_unlock(void) {
    if (--gc_lock_depth == 0)
        pthread_mutex_unlock(&gc_mutex);
}

// Discard the acquisition held across fork, preserving any outer guards.
void nat_rust_gc_reset_lock_after_fork(void) {
    pthread_mutex_init(&gc_mutex, NULL);
    if (--gc_lock_depth != 0)
        pthread_mutex_lock(&gc_mutex);
}
