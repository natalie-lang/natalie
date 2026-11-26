#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" TimeState *nat_rust_time_state(TimeObject *time) noexcept {
    return time->state();
}

extern "C" Rust::Status nat_rust_time_allocate(uint64_t klass, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(TimeObject::create(nat_llvm_unpack(klass).as_class())); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_time_exact_number_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "can't convert {} into an exact number", nat_llvm_unpack(value).klass()->inspected(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_time_format(const struct tm *, const char *, size_t, size_t, std::exception_ptr *, uint64_t *) noexcept;

Value TimeObject::build_string(const tm *time, const char *format, Encoding encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_time_format(time, format, strlen(format), static_cast<size_t>(encoding), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value TimeObject::to_s(Env *env) {
    return Value(this).send(env, "to_s"_s);
}

}
