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

static inline bool flags_is_readable(const int flags) {
    return (flags & (O_RDONLY | O_WRONLY | O_RDWR)) != O_WRONLY;
}

static inline bool flags_is_writable(const int flags) {
    return (flags & (O_RDONLY | O_WRONLY | O_RDWR)) != O_RDONLY;
}

void IoObject::raise_if_closed(Env *env) const {
    if (m_state.closed) env->raise("IOError", "closed stream");
}

int IoObject::fileno() const {
    return m_state.fileno;
}

int IoObject::fmode_from_oflags(int oflags) {
    int fmode = 0;
    if (flags_is_readable(oflags)) fmode |= FMODE_READABLE;
    if (flags_is_writable(oflags)) fmode |= FMODE_WRITABLE;
    return fmode;
}

int IoObject::fileno(Env *env) const {
    raise_if_closed(env);
    return m_state.fileno;
}

#define NAT_READ_BYTES 1024

extern "C" Rust::Status nat_rust_io_close_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_io_binmode_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_io_close_on_exec_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_io_autoclose_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_io_nonblock_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_io_try_convert_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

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

extern "C" Rust::Status nat_rust_io_select_read_operation(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

void IoObject::select_read(Env *env) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_select_read_operation(env, nat_llvm_pack(const_cast<IoObject *>(this)), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" void nat_rust_io_adopt_class(IoObject *io, Object *other) noexcept {
    io->adopt_class(other);
}

extern "C" void nat_rust_thread_wake_all() noexcept {
    ThreadObject::wake_all();
}

extern "C" bool nat_rust_io_value_is_encoding(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_encoding();
}

extern "C" bool nat_rust_io_value_is_io(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_io();
}

extern "C" Rust::Status nat_rust_io_close_process(Env *env, IoObject *io, int *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *state = io->state();
        *result = pclose2(state->fileptr, state->pid);
        set_status_object(env, state->pid, *result);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_io_initialize(Env *, uint64_t, const Args *, const Rust::Keyword *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Value IoObject::initialize(Env *env, Args &&args, Block *block) {
    auto kwargs = args.pop_keyword_hash();
    const Rust::Keyword keywords[] = { Rust::Keyword { nat_llvm_pack(kwargs ? Value(kwargs) : Value::nil()), kwargs != nullptr } };
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_initialize(env, nat_llvm_pack(this), &args, keywords, block, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

Value IoObject::autoclose(Env *env, Value value) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_autoclose_operation(env, nat_llvm_pack(this), nat_llvm_pack(value), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IoObject::binmode(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_binmode_operation(env, nat_llvm_pack(this), nat_llvm_pack(Value::nil()), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IoObject::close(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_close_operation(env, nat_llvm_pack(this), nat_llvm_pack(Value::nil()), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IoObject::set_close_on_exec(Env *env, Value value) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_close_on_exec_operation(env, nat_llvm_pack(this), nat_llvm_pack(value), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}
Value IoObject::set_encoding(Env *env, Optional<EncodingObject *> ext_arg, Optional<EncodingObject *> int_arg) {
    auto e = ext_arg && ext_arg.value() ? Value(ext_arg.value()) : Value::nil();
    auto i = int_arg && int_arg.value() ? Value(int_arg.value()) : Value::nil();
    return set_encoding(env, e, i);
}

extern "C" Rust::Status nat_rust_io_set_encoding_operation(Env *, uint64_t, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

Value IoObject::set_encoding(Env *env, Optional<Value> ext_arg, Optional<Value> int_arg) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_set_encoding_operation(env, nat_llvm_pack(this), nat_llvm_pack(ext_arg.value_or(Value::nil())), nat_llvm_pack(int_arg.value_or(Value::nil())), ext_arg.has_value(), int_arg.has_value(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

void IoObject::set_nonblock(Env *env, bool enable) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_nonblock_operation(env, nat_llvm_pack(const_cast<IoObject *>(this)), nat_llvm_pack(bool_object(enable)), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

IoObject *IoObject::to_io(Env *env) {
    return this;
}

Value IoObject::try_convert(Env *env, Value val) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_io_try_convert_operation(env, nat_llvm_pack(Value::nil()), nat_llvm_pack(val), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// This is a variant of getbyte that raises EOFError
// This is a variant of gets that raises EOFError
// NATFIXME: Add arguments when those features are
//  added to IOObject::gets()
void IoObject::build_constants(Env *, ClassObject *klass) {
    klass->const_set("SEEK_SET"_s, Value::integer(SEEK_SET));
    klass->const_set("SEEK_CUR"_s, Value::integer(SEEK_CUR));
    klass->const_set("SEEK_END"_s, Value::integer(SEEK_END));
    klass->const_set("SEEK_DATA"_s, Value::integer(SEEK_DATA));
    klass->const_set("SEEK_HOLE"_s, Value::integer(SEEK_HOLE));

    klass->const_set("READABLE"_s, Value::integer(WAIT_READABLE));
    klass->const_set("PRIORITY"_s, Value::integer(WAIT_PRIORITY));
    klass->const_set("WRITABLE"_s, Value::integer(WAIT_WRITABLE));
}

extern "C" IoState *nat_rust_io_state(IoObject *io) noexcept {
    return io->state();
}

extern "C" Rust::Status nat_rust_io_read_buffer(IoObject *io, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *state = io->state();
        if (!state->read_buffer)
            state->read_buffer = StringObject::create("", Encoding::ASCII_8BIT);
        return nat_llvm_pack(state->read_buffer);
    },
        native_exception, payload);
}

extern "C" void nat_rust_io_set_string_bytes(StringObject *string, const char *bytes, size_t length) noexcept {
    String copy(bytes ? bytes : "", length);
    string->set_str(std::move(copy));
}

extern "C" bool nat_rust_io_value_is_symbol(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_symbol();
}

extern "C" bool nat_rust_io_value_is_array(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_array();
}

}
