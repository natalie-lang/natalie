#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/ioutil.hpp"
#include "natalie/llvm_runtime.hpp"
#include "tm/defer.hpp"
#include "tm/recursion_guard.hpp"

#include <fcntl.h>
#include <limits.h>
#include <math.h>
#include <sys/ioctl.h>
#include <sys/select.h>
#include <unistd.h>

namespace Natalie {

extern "C" uint64_t nat_rust_new_standard_io(int, int) noexcept;
extern "C" int nat_rust_io_descriptor(uint64_t) noexcept;

Value io_new_standard_stream(int fileno, int fmode) {
    return nat_llvm_unpack(nat_rust_new_standard_io(fileno, fmode));
}

int io_fileno(Value io) {
    return nat_rust_io_descriptor(nat_llvm_pack(io));
}

extern "C" Rust::Status nat_rust_io_open_process(Env *env, uint64_t command, uint64_t mode, int *fd, int *pid, FILE **fileptr, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        pid_t child;
        auto *file = popen2(nat_llvm_unpack(command).as_string()->c_str(), nat_llvm_unpack(mode).as_string()->c_str(), child);
        if (!file)
            env->raise_errno();
        *fd = ::fileno(file);
        *pid = child;
        *fileptr = file;
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" int nat_rust_thread_wake_pipe() noexcept {
    return ThreadObject::wake_pipe_read_fileno();
}

extern "C" void nat_rust_thread_clear_wake_pipe() noexcept {
    ThreadObject::clear_wake_pipe();
}

extern "C" void nat_rust_thread_set_sleeping(bool sleeping) noexcept {
    ThreadObject::set_current_sleeping(sleeping);
}

extern "C" Rust::Status nat_rust_thread_deliver_blocking(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        ThreadObject::deliver_current_pending(env, ThreadObject::CheckpointKind::Blocking);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_thread_wake_all() noexcept {
    ThreadObject::wake_all();
}

extern "C" Rust::Status nat_rust_io_close_process(Env *env, FILE *fileptr, int pid, int *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *result = pclose2(fileptr, pid);
        set_status_object(env, pid, *result);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

void build_io_constants(ClassObject *klass) {
    klass->const_set("SEEK_SET"_s, Value::integer(SEEK_SET));
    klass->const_set("SEEK_CUR"_s, Value::integer(SEEK_CUR));
    klass->const_set("SEEK_END"_s, Value::integer(SEEK_END));
    klass->const_set("SEEK_DATA"_s, Value::integer(SEEK_DATA));
    klass->const_set("SEEK_HOLE"_s, Value::integer(SEEK_HOLE));

    klass->const_set("READABLE"_s, Value::integer(1));
    klass->const_set("PRIORITY"_s, Value::integer(2));
    klass->const_set("WRITABLE"_s, Value::integer(4));
}

extern "C" void nat_rust_io_set_string_bytes(StringObject *string, const char *bytes, size_t length) noexcept {
    String copy(bytes ? bytes : "", length);
    string->set_str(std::move(copy));
}

}
