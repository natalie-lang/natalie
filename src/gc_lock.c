// The collector's lock. It is recursive because runtime code that holds it
// can allocate, and allocating takes it again.
#include <pthread.h>

static pthread_mutex_t gc_mutex;
static pthread_once_t gc_mutex_once = PTHREAD_ONCE_INIT;

static void initialize_gc_mutex(void) {
    pthread_mutexattr_t attributes;
    pthread_mutexattr_init(&attributes);
    pthread_mutexattr_settype(&attributes, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(&gc_mutex, &attributes);
    pthread_mutexattr_destroy(&attributes);
}

void nat_rust_gc_lock(void) {
    pthread_once(&gc_mutex_once, initialize_gc_mutex);
    pthread_mutex_lock(&gc_mutex);
}

void nat_rust_gc_unlock(void) {
    pthread_mutex_unlock(&gc_mutex);
}

// A forked child has only the forking thread, which may have held the lock.
void nat_rust_gc_reset_lock_after_fork(void) {
    pthread_once(&gc_mutex_once, initialize_gc_mutex);
    initialize_gc_mutex();
}
