// Conservative root scanning: reads raw stack and register words for the
// collector (src/gc.rs), which keeps the ones that point into the heap.
#if !defined(__APPLE__)
#define _GNU_SOURCE
#endif

#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/mman.h>
#include <unistd.h>

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define NAT_ASAN 1
#endif
#endif
#if defined(__SANITIZE_ADDRESS__)
#define NAT_ASAN 1
#endif

#ifdef NAT_ASAN
#include <sanitizer/asan_interface.h>
#define NAT_NO_ASAN __attribute__((no_sanitize("address")))
#else
#define NAT_NO_ASAN
#endif

void nat_rust_mark_words(void *visitor, const uintptr_t *words, size_t count);

// A suspended thread may own an allocator lock. Use a mapping for mark
// storage so growing it while threads are stopped bypasses the allocator.
void *nat_gc_map_mark_storage(size_t size) {
    void *address = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    return address == MAP_FAILED ? NULL : address;
}

void nat_gc_unmap_mark_storage(void *address, size_t size) {
    munmap(address, size);
}

enum { BATCH_SIZE = 64 };

NAT_NO_ASAN static void scan_range(void *visitor, const char *start, const char *end, void *fake_stack) {
    uintptr_t words[BATCH_SIZE];
    while (start < end) {
        size_t count = 0;
        while (count < BATCH_SIZE && start < end) {
            words[count++] = *(const uintptr_t *)start;
            start += sizeof(uintptr_t);
        }
        nat_rust_mark_words(visitor, words, count);
#ifdef NAT_ASAN
        // Under ASan, locals can live in a "fake stack" frame that a real
        // stack word points into; scan that frame too.
        if (fake_stack) {
            for (size_t i = 0; i < count; i++) {
                void *begin = NULL;
                void *frame_end = NULL;
                if (__asan_addr_is_in_fake_stack(fake_stack, (void *)words[i], &begin, &frame_end))
                    scan_range(visitor, begin, frame_end, NULL);
            }
        }
#else
        (void)fake_stack;
#endif
    }
}

// Marks what the words in [start, end) point to. `fake_stack` is the ASan
// fake stack of the stack being scanned, or null.
NAT_NO_ASAN void nat_gc_scan_memory(void *visitor, const void *start, const void *end, void *fake_stack) {
    scan_range(visitor, start, end, fake_stack);
}

// Marks what the current thread's registers and stack (up to
// `start_of_stack`) point to.
NAT_NO_ASAN void nat_gc_scan_current_stack(void *visitor, const void *start_of_stack) {
    jmp_buf registers;
    setjmp(registers);
    scan_range(visitor, (const char *)&registers, (const char *)&registers + sizeof(registers), NULL);
    void *fake_stack = NULL;
#ifdef NAT_ASAN
    fake_stack = __asan_get_current_fake_stack();
#endif
    volatile uintptr_t marker = 0;
    scan_range(visitor, (const char *)&marker, start_of_stack, fake_stack);
}

// One persistent helper shares tracing with the collector. The GC lock
// serializes startup, collection, fork and shutdown. Only the collector and
// helper touch this mutex, so a suspended mutator cannot hold it.
static pthread_t marker;
static pthread_mutex_t marker_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static void *task;
static bool ready, quitting, attempted;
static pid_t owner;

void nat_rust_mark_worker(void *context, size_t index);
uint64_t nat_thread_fork_generation(void);

static void *mark_worker(void *unused) {
    (void)unused;
    pthread_mutex_lock(&marker_mutex);
    ready = true;
    pthread_cond_signal(&changed);
    for (;;) {
        while (!task && !quitting)
            pthread_cond_wait(&changed, &marker_mutex);
        if (quitting)
            break;
        void *context = task;
        pthread_mutex_unlock(&marker_mutex);
        nat_rust_mark_worker(context, 1);
        pthread_mutex_lock(&marker_mutex);
        task = NULL;
        pthread_cond_signal(&changed);
    }
    pthread_mutex_unlock(&marker_mutex);
    return NULL;
}

// Start and park the helper before suspending anyone. A child has no
// helper and must never touch the inherited synchronization primitives.
bool nat_gc_prepare_marker(void) {
    if (attempted)
        return owner == getpid();
    attempted = true;
    if (nat_thread_fork_generation() || sysconf(_SC_NPROCESSORS_ONLN) < 2)
        return false;
    sigset_t saved, all;
    sigfillset(&all);
    if (pthread_sigmask(SIG_SETMASK, &all, &saved))
        return false;
    int error = pthread_create(&marker, NULL, mark_worker, NULL);
    pthread_sigmask(SIG_SETMASK, &saved, NULL);
    if (error)
        return false;
    pthread_mutex_lock(&marker_mutex);
    while (!ready)
        pthread_cond_wait(&changed, &marker_mutex);
    pthread_mutex_unlock(&marker_mutex);
    owner = getpid();
    return true;
}

void nat_gc_parallel_mark(void *context) {
    pthread_mutex_lock(&marker_mutex);
    task = context;
    pthread_cond_signal(&changed);
    pthread_mutex_unlock(&marker_mutex);
    nat_rust_mark_worker(context, 0);
    pthread_mutex_lock(&marker_mutex);
    while (task)
        pthread_cond_wait(&changed, &marker_mutex);
    pthread_mutex_unlock(&marker_mutex);
}

void nat_gc_stop_marker(void) {
    attempted = true;
    if (owner != getpid())
        return;
    pthread_mutex_lock(&marker_mutex);
    quitting = true;
    pthread_cond_signal(&changed);
    pthread_mutex_unlock(&marker_mutex);
    pthread_join(marker, NULL);
    owner = 0;
}
