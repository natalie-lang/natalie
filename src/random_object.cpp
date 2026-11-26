#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

// Keep these tags in sync with src/random_object.rs.
enum class RandomError : uint8_t {
    InvalidArgument,
    InvalidArgumentText,
    BadRange,
    NegativeSize,
};

extern "C" Rust::Status nat_rust_random_error(Env *env, RandomError error, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto argument = nat_llvm_unpack(value);
        switch (error) {
        case RandomError::InvalidArgument:
            env->raise("ArgumentError", "invalid argument - {}", argument.inspected(env));
        case RandomError::InvalidArgumentText:
            env->raise("ArgumentError", "invalid argument - {}", argument.to_s(env)->string());
        case RandomError::BadRange:
            env->raise("ArgumentError", "bad value for range");
        case RandomError::NegativeSize:
            env->raise("ArgumentError", "negative string size (or size too big)");
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" RandomState *nat_rust_random_state(RandomObject *random) noexcept {
    return random->state();
}

}
