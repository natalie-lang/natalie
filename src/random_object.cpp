#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <natalie/random_object.hpp>
#include <random>

namespace Natalie {

Value RandomObject::initialize(Env *env, Optional<Value> seed_arg) {
    nat_int_t seed;
    if (!seed_arg) {
        seed = (nat_int_t)std::random_device()();
    } else {
        auto value = seed_arg.value();
        if (value.is_float())
            value = value.as_float()->to_i(env);
        seed = IntegerMethods::convert_to_nat_int_t(env, value);
    }
    reseed(seed);
    return this;
}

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

extern "C" Rust::Status nat_rust_random_rand(Env *, MersenneTwister *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_random_bytes(Env *, MersenneTwister *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value RandomObject::bytes(Env *env, Value size) {
    RandomObject *volatile owner = this;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_random_bytes(env, m_generator, nat_llvm_pack(size), &native_exception, &payload);
    static_cast<void>(owner);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RandomObject::rand(Env *env, Optional<Value> max_arg) {
    RandomObject *volatile owner = this;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_random_rand(env, m_generator, nat_llvm_pack(max_arg.value_or(Value::nil())), max_arg.has_value(), &native_exception, &payload);
    static_cast<void>(owner);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
