#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_arithmetic_sequence_yield_all(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

static Value yield_all(Env *env, Value self, Args &&args, Block *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_arithmetic_sequence_yield_all(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0)), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Runs Enumerator#initialize with a block that feeds the yielder every
// element of the sequence.
extern "C" Rust::Status nat_rust_arithmetic_sequence_initialize(Env *env, uint64_t sequence_bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto sequence = nat_llvm_unpack(sequence_bits);
        auto Enumerator = GlobalEnv::the()->Object()->const_fetch("Enumerator"_s).as_module();
        auto method_info = Enumerator->find_method(env, "initialize"_s);
        method_info.method()->call(env, sequence, {}, Block::create(*env, sequence, yield_all, 1));
        return sequence_bits;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_progression_box(Env *env, double input, bool integer, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (!integer && input == std::numeric_limits<double>::infinity())
            return nat_llvm_pack(float_new(std::numeric_limits<double>::infinity()));
        Value value = float_new(input);
        return integer ? nat_llvm_pack(value.to_int(env)) : nat_llvm_pack(value);
    },
        native_exception, payload);
}

enum class ProgressionOperation : uint8_t {
    Add,
    Multiply,
    Greater,
    Less,
    Infinite,
    Float,
    Yield,
    Subtract,
    Divide,
    Floor,
    ToInteger,
    IntegerDifference,
    IntegerQuotient,
    IntegerRemainder,
};

extern "C" Rust::Status nat_rust_progression_operation(Env *env, uint64_t receiver, uint64_t argument, ProgressionOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(receiver);
        auto arg = nat_llvm_unpack(argument);
        switch (operation) {
        case ProgressionOperation::Add:
            return nat_llvm_pack(value.send(env, "+"_s, { arg }));
        case ProgressionOperation::Multiply:
            return nat_llvm_pack(value.send(env, "*"_s, { arg }));
        case ProgressionOperation::Greater:
            return nat_llvm_pack(value.send(env, ">"_s, { arg }));
        case ProgressionOperation::Less:
            return nat_llvm_pack(value.send(env, "<"_s, { arg }));
        case ProgressionOperation::Infinite:
            return nat_llvm_pack(value.send(env, "infinite?"_s));
        case ProgressionOperation::Float:
            return nat_llvm_pack(value.to_f(env));
        case ProgressionOperation::Yield:
            return nat_llvm_pack(value.send(env, "<<"_s, { arg }));
        case ProgressionOperation::Subtract:
            return nat_llvm_pack(value.send(env, "-"_s, { arg }));
        case ProgressionOperation::Divide:
            return nat_llvm_pack(value.send(env, "/"_s, { arg }));
        case ProgressionOperation::Floor:
            return nat_llvm_pack(value.send(env, "floor"_s));
        case ProgressionOperation::ToInteger:
            return nat_llvm_pack(value.to_int(env));
        case ProgressionOperation::IntegerDifference:
            return nat_llvm_pack(IntegerMethods::sub(env, value.integer(), arg));
        case ProgressionOperation::IntegerQuotient:
            return nat_llvm_pack(IntegerMethods::div(env, value.integer(), arg));
        case ProgressionOperation::IntegerRemainder:
            return nat_llvm_pack(IntegerMethods::mod(env, value.integer(), arg));
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

enum class ProgressionLastError : uint8_t {
    Endless,
    NegativeCount,
    CountTooLarge,
};

extern "C" Rust::Status nat_rust_progression_last_error(Env *env, ProgressionLastError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case ProgressionLastError::Endless:
            env->raise("RangeError", "cannot get the last element of endless arithmetic sequence");
        case ProgressionLastError::NegativeCount:
            env->raise("ArgumentError", "negative array size");
        case ProgressionLastError::CountTooLarge:
            env->raise("RangeError", "bignum too big to convert into 'long'");
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

}
