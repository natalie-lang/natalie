#include "../include/natalie/cext/ruby/io.h"

#include <fcntl.h>
#include <poll.h>
#include <unistd.h>

extern uint32_t nat_cext_get_open_io(void *, VALUE, VALUE *);
extern uint32_t nat_cext_io_stdio(void *, VALUE, VALUE *);
extern uint32_t nat_cext_io_check_mode(void *, VALUE, bool, VALUE *);
extern uint32_t nat_cext_wait_descriptor(void *, int, bool, VALUE *);
extern void nat_rust_gc_lock(void);
extern void nat_rust_gc_unlock(void);

rb_io_t *rb_io_get_open_file(VALUE io) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_get_open_io(nat_c_extension_env(), io, &payload);
    nat_rust_gc_lock();
    return (rb_io_t *)(uintptr_t)nat_c_extension_outcome(status, payload);
}

FILE *rb_io_stdio_file(rb_io_t *io) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_stdio(nat_c_extension_env(), (VALUE)(uintptr_t)io, &payload);
    nat_rust_gc_lock();
    return (FILE *)(uintptr_t)nat_c_extension_outcome(status, payload);
}

static void check_io_mode(rb_io_t *io, bool writable) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_check_mode(nat_c_extension_env(), (VALUE)(uintptr_t)io, writable, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
}

void rb_io_check_readable(rb_io_t *io) { check_io_mode(io, false); }
void rb_io_check_writable(rb_io_t *io) { check_io_mode(io, true); }

static int wait_descriptor(int descriptor, bool writable) {
    if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)
        return 0;
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_wait_descriptor(nat_c_extension_env(), descriptor, writable, &payload);
    nat_rust_gc_lock();
    return RTEST(nat_c_extension_outcome(status, payload));
}

int rb_io_wait_readable(int descriptor) { return wait_descriptor(descriptor, false); }
int rb_io_wait_writable(int descriptor) { return wait_descriptor(descriptor, true); }

FILE *nat_cext_open_stdio(int descriptor, int mode) {
    // The FILE and Ruby IO share the file position. Owning a duplicate
    // lets the stream be destroyed without taking over the Ruby descriptor.
    int copy = fcntl(descriptor, F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
    if (copy < 0)
        return NULL;
    FILE *stream = fdopen(copy, mode == FMODE_READWRITE ? "r+" : mode == FMODE_WRITABLE ? "w"
                                                                                        : "r");
    if (!stream) {
        int saved_errno = errno;
        close(copy);
        errno = saved_errno;
        return NULL;
    }
    setvbuf(stream, NULL, _IONBF, 0);
    return stream;
}

int nat_cext_poll_io(int descriptor, int wake, bool writable) {
    struct pollfd descriptors[] = {
        { .fd = descriptor, .events = writable ? POLLOUT : POLLIN },
        { .fd = wake, .events = POLLIN },
    };
    int result = poll(descriptors, 2, -1);
    if (result < 0)
        return -1;
    if (descriptors[0].revents & POLLNVAL) {
        errno = EBADF;
        return -1;
    }
    return (descriptors[0].revents ? 1 : 0) | (descriptors[1].revents ? 2 : 0);
}
